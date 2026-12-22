use gitvane_core::remote_integrations::{RemoteIntegrationStatus, remote_integrations};
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    CardTarget, PendingChange, RepositoryGrantRow, RepositoryHead, RepositorySettingsAction,
    RepositorySettingsBody, RepositorySettingsContext, RepositorySettingsModel,
    RepositorySettingsTab, RevokeRefusal,
};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderRepository,
};
use shared_types::repository_settings::{RepositorySettings, RepositorySettingsOperation};
use shared_types::{RemoteEntry, TrackerConnection, TrackerSource};
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};

const PATH: &str = "/work/repo";
const BRANCH: &str = "main";
const EXPECTED_TABS: usize = 5;
const EXPECTED_REMOTES: usize = 3;
const EXPECTED_GRANTS: usize = 2;
const GENERAL_ROWS: usize = 4;
const AGENT_ROWS: usize = 1;
const OUT_OF_RANGE_TIMESTAMP: i64 = i64::MAX;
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
    head: RepositoryHead<'a>,
) -> RepositorySettingsContext<'a> {
    RepositorySettingsContext { path: PATH, head, remotes }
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
    assert_eq!(model.body(context(&remotes, RepositoryHead::Branch(BRANCH))).unwrap(), None);
    model.set_settings(RepositorySettings::default());
    let rows = rows(model.body(context(&remotes, RepositoryHead::Branch(BRANCH))).unwrap());
    assert_eq!(rows.len(), GENERAL_ROWS);
    assert_eq!(rows[0].detail, PATH);
    assert_eq!(rows[1].detail, BRANCH);
    assert!(rows[2].detail.contains("origin") && rows[2].detail.contains("other"));
    assert_eq!(
        rows[3].actions.first().map(|(action, _)| action.clone()),
        Some(RepositorySettingsAction::ToggleStructuralMerge)
    );
}

#[test]
fn general_reports_detached_head_and_missing_remotes() {
    let mut model = RepositorySettingsModel::default();
    model.open(RepositorySettingsTab::General);
    model.set_settings(RepositorySettings::default());
    let rows = rows(model.body(context(&[], RepositoryHead::Detached)).unwrap());
    assert_eq!(rows[1].detail, copy::DETACHED_HEAD);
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
    assert_eq!(model.body(context(&[], RepositoryHead::Detached)).unwrap(), None);
    model.set_settings(RepositorySettings::default());
    let rows = rows(model.body(context(&[], RepositoryHead::Detached)).unwrap());
    assert_eq!(rows.len(), AGENT_ROWS);
    assert!(rows[0].detail.ends_with(copy::REPO_SETTINGS_AGENTS_DESCRIPTION));
    assert_eq!(
        rows[0].actions.first().map(|(action, _)| action.clone()),
        Some(RepositorySettingsAction::ToggleOsSandbox)
    );
}

#[test]
fn integrations_classify_each_remote_against_connected_accounts() {
    let remotes = remotes();
    let unchecked = remote_integrations(&remotes, None).unwrap();
    assert_eq!(unchecked.len(), EXPECTED_REMOTES);
    assert_eq!(unchecked[0].status, RemoteIntegrationStatus::Unchecked(ProviderKind::GitHub));
    assert_eq!(unchecked[2].status, RemoteIntegrationStatus::Unknown);
    let accounts = [account(ProviderKind::GitHub, "octo", "https://github.com")];
    let checked = remote_integrations(&remotes, Some(&accounts)).unwrap();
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
    let rows = rows(model.body(context(&remotes, RepositoryHead::Branch(BRANCH))).unwrap());
    assert_eq!(rows.len(), EXPECTED_REMOTES);
    assert!(rows[0].detail.contains("octo"));
    assert!(rows[0].detail.starts_with(copy::REPO_SETTINGS_PROVIDER_GITHUB));
    assert!(rows[1].detail.ends_with(copy::REPO_SETTINGS_NOT_CONNECTED));
    assert_eq!(rows[2].detail, copy::REPO_SETTINGS_PROVIDER_UNKNOWN);
    assert_eq!(
        model.body(context(&[], RepositoryHead::Detached)).unwrap(),
        Some(RepositorySettingsBody::Notice(copy::REPO_SETTINGS_NO_REMOTES))
    );
}

#[test]
fn rules_is_an_unavailable_notice() {
    let mut model = RepositorySettingsModel::default();
    model.open(RepositorySettingsTab::Rules);
    assert_eq!(
        model.body(context(&[], RepositoryHead::Detached)).unwrap(),
        Some(RepositorySettingsBody::Notice(copy::REPO_SETTINGS_RULES_UNAVAILABLE))
    );
    model.close();
    assert_eq!(model.tab(), None);
}

fn access_grants(model: &RepositorySettingsModel) -> Option<Vec<RepositoryGrantRow>> {
    match model.body(context(&[], RepositoryHead::Detached)).unwrap() {
        Some(RepositorySettingsBody::Access(body)) => body.grants.map(|grants| grants.to_vec()),
        other => panic!("expected the access body, got {other:?}"),
    }
}

#[test]
fn access_lists_grants_with_revoke_by_identity() {
    let mut model = RepositorySettingsModel::default();
    model.open(RepositorySettingsTab::Access);
    assert_eq!(access_grants(&model), None);
    model.set_grants(grants()).expect("valid grants");
    let rows = access_grants(&model).expect("loaded grants");
    assert_eq!(rows.len(), EXPECTED_GRANTS);
    assert_eq!(rows[0].path, "/work/a");
    assert!(rows[0].active);
    assert!(!rows[1].active);
    assert_eq!(rows[1].identity, "b");
    model
        .set_grants(RepositoryGrantList { grants: Vec::new(), unreadable_count: 0 })
        .expect("empty");
    assert_eq!(access_grants(&model), Some(Vec::new()));
}

#[test]
fn revoke_asks_for_confirmation_and_refuses_open_or_stale_grants() {
    let mut model = RepositorySettingsModel::default();
    model.set_grants(grants()).expect("valid grants");
    assert_eq!(model.confirmation(), None);
    assert_eq!(model.request_revoke("a", "/work/a"), Err(RevokeRefusal::OpenRepository));
    assert_eq!(model.request_revoke("missing", PATH), Err(RevokeRefusal::Stale));
    assert_eq!(model.confirmation(), None);
    assert_eq!(model.request_revoke("b", PATH), Ok(()));
    assert_eq!(model.confirmation().map(|text| text.subject), Some("/work/b".to_owned()));
    model.cancel_revoke();
    assert!(matches!(model.confirm_revoke(), Ok(None)));
    assert_eq!(model.request_revoke("b", PATH), Ok(()));
    assert_eq!(
        model.confirm_revoke().expect("pending"),
        Some(PendingChange::Revoke("b".to_owned()))
    );
    assert_eq!(model.confirmation(), None);
}

#[test]
fn grants_with_an_out_of_range_time_are_a_typed_error_not_a_silent_drop() {
    let mut model = RepositorySettingsModel::default();
    let mut bad = grant("c", "/work/c", true);
    bad.granted_at_unix_seconds = OUT_OF_RANGE_TIMESTAMP;
    let list =
        RepositoryGrantList { grants: vec![grant("a", "/work/a", true), bad], unreadable_count: 0 };
    let error = model.set_grants(list).expect_err("out-of-range timestamp");
    assert!(error.to_string().contains("/work/c"));
    model.open(RepositorySettingsTab::Access);
    assert_eq!(access_grants(&model), None);
}

fn linked(url: &str, kind: ProviderKind) -> RepositorySettingsModel {
    let mut model = RepositorySettingsModel::default();
    let repository = ProviderRepository {
        connection_id: "connected".into(),
        remote_id: "widgets".into(),
        full_path: "acme/widgets".into(),
        web_url: url.into(),
        can_write: false,
    };
    model.set_provider(Some((repository, kind)));
    model
}

fn tracked(source: TrackerSource) -> RepositorySettingsModel {
    let mut model = RepositorySettingsModel::default();
    model.set_trackers(vec![TrackerConnection {
        connection_id: "tracker".into(),
        label: "Tracker".into(),
        base_url: "https://tracker.example/jira/".into(),
        source,
    }]);
    model
}

#[test]
fn connected_provider_links_preserve_repository_and_entity_for_in_app_navigation() {
    let oid = "a".repeat(40);
    for (web_url, prefix, pulls, kind) in [
        (
            "https://github.com/acme/widgets",
            "https://github.com/acme/widgets",
            "pull",
            ProviderKind::GitHub,
        ),
        (
            "https://forge.example/team/acme/widgets/",
            "https://forge.example/team/acme/widgets/-",
            "merge_requests",
            ProviderKind::GitLab,
        ),
    ] {
        let model = linked(web_url, kind);
        assert_eq!(
            model.markdown_link_target(&format!("{prefix}/{pulls}/572#discussion")),
            Some(CardTarget::PullRequest(572))
        );
        assert_eq!(
            model.markdown_link_target(&format!("{prefix}/issues/573?tab=comments")),
            Some(CardTarget::Reference("acme/widgets#573".into()))
        );
        let url = format!("{prefix}/commit/{oid}");
        assert_eq!(
            model.markdown_link_target(&url),
            Some(CardTarget::Commit { oid: oid.clone(), url })
        );
    }
}

#[test]
fn foreign_malformed_and_unsafe_links_do_not_resolve_to_connected_entities() {
    let model = linked("https://github.com/acme/widgets", ProviderKind::GitHub);
    for url in [
        "https://github.com.evil.example/acme/widgets/pull/572",
        "https://github.com/other/widgets/pull/572",
        "https://github.com/acme/widgets-more/pull/572",
        "https://github.com/acme/widgets/pull/0",
        "https://github.com/acme/widgets/pull/+572",
        "https://github.com/acme/widgets/pull/572/../../other",
        "https://github.com/acme/widgets/commit/HEAD",
        "https://github.com/acme/widgets/commit/aaaaaaa/extra",
        "javascript:alert(1)",
        "file:///repository/commit/aaaaaaa",
    ] {
        assert_eq!(model.markdown_link_target(url), None, "{url}");
    }
}

#[test]
fn tracker_links_require_the_connected_origin_and_a_complete_issue_key() {
    let jira = tracked(TrackerSource::Jira);
    assert_eq!(
        jira.markdown_link_target("https://tracker.example/jira/browse/NGG-4288"),
        Some(CardTarget::Reference("NGG-4288".into()))
    );
    for url in [
        "https://tracker.example.evil/jira/browse/NGG-4288",
        "https://tracker.example/jira/browse/NGG-4288/extra",
    ] {
        assert_eq!(jira.markdown_link_target(url), None, "{url}");
    }
    let youtrack = tracked(TrackerSource::YouTrack);
    for suffix in ["NGG-4288", "ngg-4288", "NGG-4288/Markdown-links", "ngg-4288/Markdown-links"] {
        let url = format!("https://tracker.example/jira/issue/{suffix}");
        assert_eq!(
            youtrack.markdown_link_target(&url),
            Some(CardTarget::Reference("NGG-4288".into()))
        );
    }
    for suffix in ["NGG-4288/../other", "NGG-4288/.", "NGG-4288/title/extra"] {
        let url = format!("https://tracker.example/jira/issue/{suffix}");
        assert_eq!(youtrack.markdown_link_target(&url), None, "{url}");
    }
}

#[test]
fn tracker_rows_offer_edit_replace_and_disconnect() {
    use gitvane_gpui::model::{ManagedCommand, tracker_rows};

    for source in [TrackerSource::YouTrack, TrackerSource::Jira] {
        let tracker = TrackerConnection {
            connection_id: "tracker".into(),
            label: "Tracker".into(),
            base_url: "https://tracker.example/".into(),
            source,
        };
        let global = tracker_rows(std::slice::from_ref(&tracker));
        assert_eq!(global.len(), 1);
        assert_eq!(global[0].actions.len(), 3);
        assert_eq!(global[0].actions[0].label, copy::REPO_SETTINGS_EDIT);
        assert_eq!(global[0].actions[1].label, "Replace token");
        assert_eq!(global[0].actions[2].label, copy::ACTION_DISCONNECT);
        assert_eq!(global[0].actions[0].command, ManagedCommand::BeginEditTracker(tracker.clone()));
        assert_eq!(global[0].actions[1].command, global[0].actions[0].command);
        assert_eq!(
            global[0].actions[2].command,
            ManagedCommand::BeginRemoveTracker(tracker.clone())
        );
        let mut model = RepositorySettingsModel::default();
        model.set_trackers(vec![tracker]);
        let rows = model.tracker_rows();
        assert_eq!(rows.len(), global.len());
        assert_eq!(
            rows[0].actions,
            [
                (RepositorySettingsAction::EditTracker("tracker".into()), copy::REPO_SETTINGS_EDIT),
                (RepositorySettingsAction::EditTracker("tracker".into()), "Replace token"),
                (
                    RepositorySettingsAction::RemoveTracker("tracker".into()),
                    copy::ACTION_DISCONNECT
                ),
            ]
        );
    }
}

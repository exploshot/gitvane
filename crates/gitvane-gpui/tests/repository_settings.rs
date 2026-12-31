use gitvane_gpui::copy;
use gitvane_gpui::model::{
    CardTarget, OpenFolder, PendingChange, RepositoryGrantRow, RepositoryHead, RepositoryKind,
    RepositorySettingsAction, RepositorySettingsBody, RepositorySettingsContext,
    RepositorySettingsModel, RepositorySettingsTab, RevokeRefusal,
};
use shared_types::provider::{ProviderKind, ProviderRepository};
use shared_types::repository_settings::{RepositorySettings, RepositorySettingsOperation};
use shared_types::{RemoteEntry, RepositoryAgentChoice, TrackerConnection, TrackerSource};
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};

const PATH: &str = "/work/repo";
const OUT_OF_RANGE_TIMESTAMP: i64 = i64::MAX;
const GRANTED_AT: i64 = 1_700_000_000;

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

fn context<'a>(
    remotes: &'a [RemoteEntry],
    head: RepositoryHead<'a>,
) -> RepositorySettingsContext<'a> {
    RepositorySettingsContext {
        kind: RepositoryKind::Git,
        path: PATH,
        remote: false,
        head,
        remotes,
    }
}

#[test]
fn toggles_flip_the_stored_value_into_a_typed_operation() {
    let mut model = RepositorySettingsModel::default();
    assert_eq!(model.toggle_operation(RepositorySettingsAction::ToggleStructuralMerge), None);
    let settings = RepositorySettings::default();
    model.set_settings(settings);
    assert_eq!(
        model.toggle_operation(RepositorySettingsAction::ToggleStructuralMerge),
        Some(RepositorySettingsOperation::SetStructuralMergeEnabled(!settings.structural_merge()))
    );
    assert_eq!(model.toggle_operation(RepositorySettingsAction::Close), None);
}

fn access_grants(model: &RepositorySettingsModel) -> Option<Vec<RepositoryGrantRow>> {
    match model.body(context(&[], RepositoryHead::Detached)).unwrap() {
        Some(RepositorySettingsBody::Access(body)) => body.grants.map(|grants| grants.to_vec()),
        other => panic!("expected the access body, got {other:?}"),
    }
}

fn folder(path: &str) -> [OpenFolder; 1] {
    [OpenFolder { path: path.to_owned(), common: None }]
}

#[test]
fn revoke_asks_for_confirmation_and_refuses_open_or_stale_grants() {
    let mut model = RepositorySettingsModel::default();
    model.set_grants(grants()).expect("valid grants");
    assert_eq!(model.confirmation(), None);
    assert_eq!(model.request_revoke("a", &folder("/work/a")), Err(RevokeRefusal::OpenRepository));
    assert_eq!(model.request_revoke("missing", &folder(PATH)), Err(RevokeRefusal::Stale));
    assert_eq!(model.confirmation(), None);
    assert_eq!(model.request_revoke("b", &folder(PATH)), Ok(()));
    assert_eq!(model.confirmation().map(|text| text.subject), Some("/work/b".to_owned()));
    model.cancel_revoke();
    assert!(matches!(model.confirm_revoke(), Ok(None)));
    assert_eq!(model.request_revoke("b", &folder(PATH)), Ok(()));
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
        jira.markdown_link_target("https://tracker.example/jira/browse/PROJ-4288"),
        Some(CardTarget::Reference("PROJ-4288".into()))
    );
    for url in [
        "https://tracker.example.evil/jira/browse/PROJ-4288",
        "https://tracker.example/jira/browse/PROJ-4288/extra",
    ] {
        assert_eq!(jira.markdown_link_target(url), None, "{url}");
    }
    let youtrack = tracked(TrackerSource::YouTrack);
    for suffix in ["PROJ-4288", "proj-4288", "PROJ-4288/Markdown-links", "proj-4288/Markdown-links"]
    {
        let url = format!("https://tracker.example/jira/issue/{suffix}");
        assert_eq!(
            youtrack.markdown_link_target(&url),
            Some(CardTarget::Reference("PROJ-4288".into()))
        );
    }
    for suffix in ["PROJ-4288/../other", "PROJ-4288/.", "PROJ-4288/title/extra"] {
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
        assert_eq!(global[0].actions[0].label, copy::REPO_SETTINGS_EDIT.as_str());
        assert_eq!(global[0].actions[1].label, "Replace token");
        assert_eq!(global[0].actions[2].label, copy::ACTION_DISCONNECT.as_str());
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
                (
                    RepositorySettingsAction::ChooseProjects("tracker".into()),
                    copy::PROJECTS_CHOOSE.as_str()
                ),
                (
                    RepositorySettingsAction::EditTracker("tracker".into()),
                    copy::REPO_SETTINGS_EDIT.as_str()
                ),
                (RepositorySettingsAction::EditTracker("tracker".into()), "Replace token"),
                (
                    RepositorySettingsAction::RemoveTracker("tracker".into()),
                    copy::ACTION_DISCONNECT.as_str()
                ),
            ]
        );
    }
}

#[test]
fn stricter_agent_choice_with_active_runs_asks_before_stopping_them() {
    let mut model = RepositorySettingsModel::default();
    model.set_agent_choice_loaded(Some(RepositoryAgentChoice::OnThisComputer));
    model.set_active_agent_runs(2);
    model.set_agent_choice(RepositoryAgentChoice::NotAllowed);
    assert_eq!(model.confirm_revoke().expect("pending"), Some(PendingChange::StopActiveAgentRuns));
    assert_eq!(model.agent_choice(), Some(RepositoryAgentChoice::NotAllowed));
}

#[test]
fn looser_agent_choice_with_active_runs_never_asks_to_stop_them() {
    let mut model = RepositorySettingsModel::default();
    model.set_agent_choice_loaded(Some(RepositoryAgentChoice::NotAllowed));
    model.set_active_agent_runs(2);
    model.set_agent_choice(RepositoryAgentChoice::OnThisComputer);
    assert!(matches!(model.confirm_revoke(), Ok(None)));
}

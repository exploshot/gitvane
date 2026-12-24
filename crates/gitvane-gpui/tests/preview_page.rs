use std::collections::HashMap;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    PreviewComponents, PreviewFile, PreviewModel, PreviewSide, PreviewStep, PreviewTarget,
};
use gpui::{WebViewHandle, is_loopback_url};
use shared_types::DiffFileStatus;
use shared_types::preview::{
    PreviewConnection, PreviewIdentity, PreviewPhase, PreviewSession, PreviewSessionOutcome,
    PreviewUnavailable,
};
use shared_types::provider::ProviderChangedFile;
use workspace_runtime::preview::{PreviewLaunch, PreviewReview, PreviewReviewState};
use workspace_runtime::preview_adapter::read_report;

const NUMBER: u64 = 7;
const PORT: u16 = 4173;

fn identity() -> PreviewIdentity {
    PreviewIdentity {
        repository_identity: "repository".to_owned(),
        provider_repository_id: "provider".to_owned(),
        pull_request_id: "pull-request".to_owned(),
        revision: "revision".to_owned(),
    }
}

fn running() -> PreviewSessionOutcome {
    PreviewSessionOutcome::Session(PreviewSession {
        identity: identity(),
        generation: 1,
        phase: PreviewPhase::Running,
        connection: PreviewConnection::Connected,
        failure: None,
        stop_reason: None,
        cleanup_error: false,
        endpoint: None,
        logs: Vec::new(),
        dropped_log_bytes: 0,
        guest_running: Some(true),
        snapshot_residue: None,
    })
}

fn opened(session: PreviewSessionOutcome) -> PreviewModel {
    let mut model = PreviewModel::default();
    let target = PreviewTarget {
        pull_request_id: "pull-request".to_owned(),
        revision: "revision".to_owned(),
    };
    model.set_targets(HashMap::from([(NUMBER, target)]));
    model.begin_open(NUMBER).expect("the target is known");
    let state = PreviewReviewState {
        identity: identity(),
        settings: None,
        session,
        preconditions: Vec::new(),
        preflight_error: None,
    };
    model.apply_open(model.sequence(), PreviewReview::Opened(Box::new(state)));
    model
}

#[test]
fn a_closed_preview_is_left_to_stop_even_when_its_start_finishes_later() {
    let mut attached = opened(running());
    attached.close();
    assert!(attached.take_abandoned().is_empty());

    let mut active = opened(running());
    active.apply_launch(active.sequence(), PreviewLaunch { session: running(), started: true });
    active.close();
    assert_eq!(active.take_abandoned(), [(identity(), 1)]);
    assert!(active.take_abandoned().is_empty());

    let mut unreadable = opened(running());
    unreadable
        .apply_launch(unreadable.sequence(), PreviewLaunch { session: running(), started: true });
    let failed_read = PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage);
    assert!(unreadable.apply_poll(unreadable.sequence(), failed_read));
    unreadable.close();
    assert_eq!(unreadable.take_abandoned(), [(identity(), 1)]);

    let mut starting = opened(PreviewSessionOutcome::Absent);
    let started = starting.sequence();
    starting.close();
    assert!(starting.take_abandoned().is_empty());
    starting.apply_launch(started, PreviewLaunch { session: running(), started: true });
    assert_eq!(starting.take_abandoned(), [(identity(), 1)]);
    starting.apply_session(started, running());
    starting.apply_launch(started, PreviewLaunch { session: running(), started: false });
    assert!(starting.take_abandoned().is_empty());
}

#[test]
fn a_preview_page_stays_on_the_loopback_origin_of_its_own_port() {
    for own in ["http://127.0.0.1:4173", "http://127.0.0.1:4173/a?b#c", "http://127.0.0.1:4173?a"] {
        assert!(is_loopback_url(PORT, own), "{own}");
        assert!(WebViewHandle::new(own, None).is_some(), "{own}");
    }
    for foreign in [
        "http://127.0.0.1:41730/",
        "http://127.0.0.1:4173@example.com/",
        "http://127.0.0.1:4173.example.com/",
        "https://127.0.0.1:4173/",
        "http://localhost:4173/",
        "file:///etc/hosts",
        "javascript:alert(1)",
    ] {
        assert!(!is_loopback_url(PORT, foreign), "{foreign}");
    }
    assert!(WebViewHandle::new("http://127.0.0.1:4173@example.com/", None).is_none());
}

fn changed(kind: DiffFileStatus, path: &str, previous: Option<&str>) -> PreviewFile {
    PreviewFile::from(&ProviderChangedFile {
        path: path.to_owned(),
        previous_path: previous.map(str::to_owned),
        mode_change: None,
        kind,
        additions: None,
        deletions: None,
        binary: None,
        patch: None,
        blob_oid: None,
    })
}

#[test]
fn a_file_is_found_only_in_the_document_that_reported_it_and_its_places_wrap_around() {
    let path = "web/src/Card.vue";
    let message = r#"{"state":"mapped","adapter":"vue","instances":[
        {"id":4,"path":"src/Card.vue"},{"id":9,"path":"src/Card.vue"}]}"#;
    let snapshot = read_report(message, "web/", &[path.to_owned()]).expect("a valid report");
    let mut components = PreviewComponents::new("web/".to_owned());
    components.begin_document(1);
    components.begin_document(2);
    components.settle(1, Ok(snapshot.clone())).expect("a late report is dropped");
    assert_eq!(components.reveal(path), None);

    components.settle(2, Ok(snapshot.clone())).expect("the current report counts");
    assert_eq!(components.reveal(path).as_deref(), Some("4"));
    assert_eq!(components.reveal(path), None);
    assert_eq!(components.step(path, PreviewStep::Previous).as_deref(), Some("9"));
    assert_eq!(components.step(path, PreviewStep::Next).as_deref(), Some("4"));
    let file = changed(DiffFileStatus::Modified, path, None);
    let view = components.view(&file, PreviewSide::Head).expect("the file has a view");
    assert_eq!(view.position, Some((1, 2)));

    assert_eq!(components.begin_publish().as_ref(), Some(&snapshot));
    components.end_publish();
    assert_eq!(components.begin_publish(), None);
    let forged = || read_report("{}", "web/", &[path.to_owned()]);
    components.settle(2, forged()).expect_err("the first bad report is a failure");
    components.begin_document(3);
    components.settle(3, forged()).expect("later reports are ignored");
    components.settle(3, Ok(snapshot)).expect("later reports are ignored");
    assert_eq!(components.step(path, PreviewStep::Next), None);
}

#[test]
fn the_page_before_looks_for_the_old_path_and_names_new_files() {
    let renamed = changed(DiffFileStatus::Renamed, "src/New.vue", Some("src/Old.vue"));
    assert_eq!(renamed.on(PreviewSide::Base), Some("src/Old.vue"));
    assert_eq!(renamed.on(PreviewSide::Head), Some("src/New.vue"));

    let components = PreviewComponents::new(String::new());
    let added = changed(DiffFileStatus::Added, "src/Added.vue", None);
    let before = components.view(&added, PreviewSide::Base).expect("the file has a view");
    assert_eq!(before.line, Some(copy::PREVIEW_FILE_NEW));
    let deleted = changed(DiffFileStatus::Deleted, "src/Gone.vue", None);
    let after = components.view(&deleted, PreviewSide::Head).expect("the file has a view");
    assert_eq!(after.line, Some(copy::PREVIEW_FILE_REMOVED));
}

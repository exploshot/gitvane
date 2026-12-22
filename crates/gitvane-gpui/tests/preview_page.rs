use std::collections::HashMap;

use gitvane_gpui::model::{PreviewModel, PreviewTarget};
use gpui::{WebViewHandle, is_loopback_url};
use shared_types::preview::{
    PreviewConnection, PreviewIdentity, PreviewPhase, PreviewSession, PreviewSessionOutcome,
    PreviewUnavailable,
};
use workspace_runtime::preview::{PreviewReview, PreviewReviewState};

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
    let state = PreviewReviewState { identity: identity(), settings: None, session };
    model.apply_open(model.sequence(), PreviewReview::Opened(Box::new(state)));
    model
}

#[test]
fn a_closed_preview_is_left_to_stop_even_when_its_start_finishes_later() {
    let mut active = opened(running());
    active.close();
    assert_eq!(active.take_abandoned(), [identity()]);
    assert!(active.take_abandoned().is_empty());

    let mut unreadable = opened(running());
    let failed_read = PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage);
    assert!(unreadable.apply_poll(unreadable.sequence(), failed_read));
    unreadable.close();
    assert_eq!(unreadable.take_abandoned(), [identity()]);

    let mut starting = opened(PreviewSessionOutcome::Absent);
    let started = starting.sequence();
    starting.close();
    assert!(starting.take_abandoned().is_empty());
    starting.apply_session(started, running());
    assert_eq!(starting.take_abandoned(), [identity()]);
}

#[test]
fn a_preview_page_stays_on_the_loopback_origin_of_its_own_port() {
    for own in ["http://127.0.0.1:4173", "http://127.0.0.1:4173/a?b#c", "http://127.0.0.1:4173?a"] {
        assert!(is_loopback_url(PORT, own), "{own}");
        assert!(WebViewHandle::new(own).is_some(), "{own}");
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
    assert!(WebViewHandle::new("http://127.0.0.1:4173@example.com/").is_none());
}

use std::collections::HashMap;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    PreviewComponents, PreviewField, PreviewFile, PreviewModel, PreviewPlaces, PreviewSide,
    PreviewStep, PreviewTarget, halts_preview_page, reopens_preview_page, storable_route,
};
use gpui::{
    WebViewEvent, WebViewHandle, WebViewNavigation, is_loopback_url, is_remote_url, loopback_route,
};
use shared_types::DiffFileStatus;
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand, PreviewConnection,
    PreviewIdentity, PreviewPhase, PreviewProposal, PreviewReadiness, PreviewRejection,
    PreviewSession, PreviewSessionOutcome, PreviewSettings, PreviewUnavailable,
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
    checked(session, Vec::new())
}

fn checked(session: PreviewSessionOutcome, preconditions: Vec<PreviewUnavailable>) -> PreviewModel {
    let mut model = PreviewModel::default();
    let target = PreviewTarget {
        pull_request_id: "pull-request".to_owned(),
        revision: "revision".to_owned(),
    };
    model.set_targets(HashMap::from([(NUMBER, target)]));
    model.begin_open(NUMBER).expect("the target is known");
    let state = PreviewReviewState {
        identity: identity(),
        foreign_commands: false,
        checkout_offered: false,
        settings: None,
        session,
        preconditions,
        preflight_error: None,
        images: None,
    };
    model.apply_open(model.sequence(), PreviewReview::Opened(Box::new(state)));
    model
}

#[test]
fn the_panel_names_why_the_preview_cannot_start_and_offers_the_image() {
    let missing = vec![PreviewUnavailable::Kvm, PreviewUnavailable::GuestImage];
    let panel = checked(PreviewSessionOutcome::Absent, missing).panel(None).expect("panel");
    assert_eq!(
        panel.blocked,
        [copy::PREVIEW_PREFLIGHT_KVM.as_str(), copy::PREVIEW_PREFLIGHT_IMAGE.as_str()]
    );
    assert!(panel.can_install && !panel.installing);
    let mut busy = checked(PreviewSessionOutcome::Absent, vec![PreviewUnavailable::GuestImage]);
    busy.installing = true;
    assert!(busy.panel(None).expect("panel").installing);
    let ready = checked(running(), vec![PreviewUnavailable::GuestImage]);
    let panel = ready.panel(None).expect("panel");
    assert!(panel.blocked.is_empty() && !panel.can_install);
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
        patch_gap: None,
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
    assert_eq!(before.line, Some(copy::PREVIEW_FILE_NEW.as_str()));
    let deleted = changed(DiffFileStatus::Deleted, "src/Gone.vue", None);
    let after = components.view(&deleted, PreviewSide::Head).expect("the file has a view");
    assert_eq!(after.line, Some(copy::PREVIEW_FILE_REMOVED.as_str()));
}

fn configured() -> PreviewSettings {
    let command =
        |args: &str| PreviewCommand { executable: "npm".to_owned(), args: vec![args.to_owned()] };
    PreviewSettings {
        identity: identity(),
        proposal: PreviewProposal {
            schema_version: PREVIEW_SCHEMA_VERSION,
            project_root: ".".to_owned(),
            image: "image".to_owned(),
            toolchain: "node".to_owned(),
            install: command("ci"),
            start: command("start"),
            readiness: PreviewReadiness { port: PORT, route: "/".to_owned() },
            capabilities: PreviewCapabilities {
                browser: true,
                screenshots: false,
                interaction: false,
            },
            egress_hosts: Vec::new(),
            requirements: Vec::new(),
            backend: None,
            recipe: None,
        },
        proposal_sha256: "digest".to_owned(),
        local_authorization: None,
    }
}

#[test]
fn the_configuration_form_starts_from_the_proposal_and_keeps_a_refused_value() {
    let mut model = opened(PreviewSessionOutcome::Absent);
    let state = PreviewReviewState {
        identity: identity(),
        foreign_commands: false,
        checkout_offered: false,
        settings: Some(configured()),
        session: PreviewSessionOutcome::Absent,
        preconditions: Vec::new(),
        preflight_error: None,
        images: None,
    };
    model.apply_open(model.sequence(), PreviewReview::Opened(Box::new(state)));
    assert!(model.begin_configure());
    model.apply_form(model.sequence(), false);
    let form = model.form().expect("the form is open");
    assert_eq!(form.text(PreviewField::Install), "npm ci");
    assert_eq!(form.text(PreviewField::Port), PORT.to_string());

    model.edit_form(PreviewField::Port, "no number".to_owned());
    assert_eq!(model.begin_save(), Some(Err(PreviewRejection::InvalidPort)));
    assert_eq!(model.form().map(|form| form.text(PreviewField::Port)), Some("no number"));

    model.edit_form(PreviewField::Port, "4000".to_owned());
    model.edit_form(PreviewField::Environment, "API_URL, SEED".to_owned());
    let (saved, edit) = model.begin_save().expect("the form is open").expect("valid values");
    assert_eq!(saved, identity());
    assert_eq!(edit.port, Some(4000));
    assert_eq!(edit.environment, Some(vec!["API_URL".to_owned(), "SEED".to_owned()]));
    assert_eq!(model.begin_save(), None);
}

#[test]
fn both_sides_share_the_place_of_their_pull_request_without_query_or_bootstrap() {
    let page = "http://127.0.0.1:4173/cart?token=secret#part";
    assert_eq!(loopback_route(PORT, page), Some("/cart"));
    assert_eq!(loopback_route(PORT, "http://127.0.0.1:41730/cart"), None);

    let mut places = PreviewPlaces::default();
    places.remember(&identity(), "/cart");
    places.remember(&identity(), "/__gitvane_preview_bootstrap/secret");
    places.remember(&identity(), "/a?token=secret");
    let before = PreviewIdentity { revision: "base".to_owned(), ..identity() };
    assert_eq!(places.place(&before), Some("/cart"));
    let other = PreviewIdentity { pull_request_id: "another".to_owned(), ..identity() };
    assert_eq!(places.place(&other), None);
}

#[test]
fn a_path_with_a_token_like_part_is_not_stored() {
    for secret in [
        "/reset/AbCdEf0123456789AbCdEf0123456789",
        "/reset/0123456789abcdef0123456789abcdef",
        "/invite/k3j9x7q2m5n8p4r6t1v0",
        "/orders/3f2b8c1e-9d4a-4f6b-8a2c-1e5d7b9c0a3f",
        "/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a",
    ] {
        assert!(!storable_route(secret), "{secret}");
    }
    for ordinary in ["/cart", "/blog/my-first-post-2026", "/orders/1234567890123456789"] {
        assert!(storable_route(ordinary), "{ordinary}");
    }
}

#[test]
fn reload_of_a_halted_page_opens_it_again_with_a_new_address() {
    let reload = WebViewNavigation::Reload;
    for halting in [WebViewEvent::Crashed, WebViewEvent::Left] {
        assert!(reopens_preview_page(reload, halts_preview_page(halting, true)), "{halting:?}");
    }
    for open in [WebViewEvent::Refused, WebViewEvent::Failed, WebViewEvent::Finished] {
        assert!(!reopens_preview_page(reload, halts_preview_page(open, true)), "{open:?}");
    }
    assert!(reopens_preview_page(reload, halts_preview_page(WebViewEvent::Failed, false)));
    assert!(!reopens_preview_page(reload, halts_preview_page(WebViewEvent::Refused, false)));
    assert!(!reopens_preview_page(WebViewNavigation::Back, true));
}

#[test]
fn only_a_link_to_another_computer_leaves_the_preview() {
    for remote in ["https://example.com/a", "http://example.com:8080/?q=a@b"] {
        assert!(is_remote_url(remote), "{remote}");
    }
    for refused in [
        "file:///etc/hosts",
        "javascript:alert(1)",
        "http://127.0.0.1:9000/",
        "http://localhost./",
        "http://example.com@127.0.0.1/",
        "https://github.com@evil.example/",
        "http://[::ffff:7f00:1]/",
        "http://[::ffff:0:0]/",
        "http://[::1]:80/",
        "https://",
    ] {
        assert!(!is_remote_url(refused), "{refused}");
    }
}

const WEB_VIEW_BACKEND: &str = include_str!("../../../vendor/gpui-pre-macos/src/web_view.rs");

fn backend_block(start: &str, end: &str) -> &'static str {
    let (_, rest) = WEB_VIEW_BACKEND.split_once(start).expect("the block starts");
    rest.split_once(end).expect("the block ends").0
}

#[test]
fn only_a_click_of_the_person_leaves_the_preview() {
    let run = backend_block("fn run_script(", "fn place(");
    let gated = "if runs_without_gesture()";
    let silent = "_evaluateJavaScriptWithoutUserGesture: &*script";
    assert!(run.find(gated).expect("gated") < run.find(silent).expect("silent"));
    let followed = backend_block("fn followed_link(", "define_class!");
    for required in [
        "!runs_without_gesture()",
        "respondsToSelector(sel!(_isUserInitiated))",
        "WKNavigationType::LinkActivated",
        "|| !initiated",
        "is_remote_url(&url)",
    ] {
        assert!(followed.contains(required), "{required}");
    }
}

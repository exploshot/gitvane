use std::cell::RefCell;
use std::rc::Rc;

use gitvane_core::remote_workers::{
    RemoteWorkerLaunch, RemoteWorkerOrigin, RemoteWorkerOutputEvent, RemoteWorkerOutputUpdate,
    RemoteWorkerProfile, RemoteWorkerStream,
};
use gitvane_gpui::element_ids::{
    CONSENT_DECLINE_SELECTOR, CONSENT_DIALOG_SELECTOR, WORKER_EMPTY_SELECTOR,
    WORKER_INPUT_SELECTOR, WORKER_LAUNCH_SELECTOR, WORKER_LOGS_SELECTOR, WORKER_PANEL_SELECTOR,
    WORKER_PROFILE_SELECTOR, WORKER_UNAVAILABLE_SELECTOR,
};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{RemoteWorkersModel, SessionKey, WorkerRun};
use gitvane_gpui::organisms::{WorkerAction, WorkerHandler, WorkerPanel, remote_worker_panel};
use gitvane_gpui::worker_reports::report_profiles_failure;
use gpui::{AppContext, Context, Render, TestAppContext, VisualTestContext, Window, div};
use gpui::{Entity, IntoElement};
use shared_types::remote_consent::ResourceBundleStatus;

mod support;

const ENDPOINT: &str = "ssh://host/repo";
const OTHER_ENDPOINT: &str = "ssh://other/repo";
const SESSION: &str = "session-aaaaaaaaaaaaaaaa";
const INCARNATION: &str = "incarnation-aaaaaaaaaaaa";
const GRANT: &str = "grant-aaaaaaaaaaaaaaaaaa";
const LEASE: &str = "0123456789abcdef0123456789abcdef";
const PROFILE: &str = "build";
const TASK: &str = "task-aaaaaaaaaaaaaaaaaa";
const STATUSES: [ResourceBundleStatus; 4] = [
    ResourceBundleStatus::Missing,
    ResourceBundleStatus::FailedVerification,
    ResourceBundleStatus::Available,
    ResourceBundleStatus::Unknown,
];

type Actions = Rc<RefCell<Vec<WorkerAction>>>;

struct PanelHost {
    profiles: Vec<RemoteWorkerProfile>,
    loading: bool,
    load_failed: bool,
    pending: bool,
    blocked: bool,
    launchable: bool,
    bundle: ResourceBundleStatus,
    run: Option<WorkerRun>,
    consent_open: bool,
    actions: Actions,
}

impl Render for PanelHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let actions = Rc::clone(&self.actions);
        let handler: WorkerHandler = Rc::new(move |action, _| actions.borrow_mut().push(action));
        let panel = WorkerPanel {
            profiles: &self.profiles,
            selected: PROFILE,
            input: "",
            input_focused: true,
            loading: self.loading,
            load_failed: self.load_failed,
            pending: self.pending,
            blocked: self.blocked,
            launchable: self.launchable,
            bundle: self.bundle,
            run: self.run.as_ref(),
            consent: None,
            consent_open: self.consent_open,
        };
        div().child(remote_worker_panel(&panel, &handler))
    }
}

fn profile() -> RemoteWorkerProfile {
    RemoteWorkerProfile { profile_id: PROFILE.to_owned(), label: PROFILE.to_owned() }
}

fn host() -> PanelHost {
    PanelHost {
        profiles: vec![profile()],
        loading: false,
        load_failed: false,
        pending: false,
        blocked: false,
        launchable: true,
        bundle: ResourceBundleStatus::Available,
        run: None,
        consent_open: false,
        actions: Rc::default(),
    }
}

fn running() -> WorkerRun {
    let session =
        SessionKey { session_id: SESSION.to_owned(), incarnation: INCARNATION.to_owned() };
    let origin = RemoteWorkerOrigin {
        endpoint: ENDPOINT.to_owned(),
        session_id: SESSION.to_owned(),
        incarnation: INCARNATION.to_owned(),
        grant_id: GRANT.to_owned(),
    };
    let mut model = RemoteWorkersModel::default();
    model.subscription_ready();
    model.begin_profiles(ENDPOINT, session.clone()).expect("capacity");
    model.finish_profiles(ENDPOINT, &session, Ok(vec![profile()]));
    model.begin_launch(ENDPOINT, &session, PROFILE, "run it").expect("launch");
    let launch = RemoteWorkerLaunch {
        origin: origin.clone(),
        profile_id: PROFILE.to_owned(),
        task_id: TASK.to_owned(),
        lease_id: LEASE.to_owned(),
    };
    model.complete_launch(ENDPOINT, &session, PROFILE, launch).expect("complete");
    let update = RemoteWorkerOutputUpdate::Chunk {
        stream: RemoteWorkerStream::Stdout,
        text: "hello".to_owned(),
    };
    let frame = RemoteWorkerOutputEvent { origin, lease_id: LEASE.to_owned(), sequence: 1, update };
    assert!(model.receive(&frame, &session));
    model.run(ENDPOINT).cloned().expect("run")
}

fn mount(cx: &mut TestAppContext, host: PanelHost) -> (Actions, &mut VisualTestContext) {
    let actions = Rc::clone(&host.actions);
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    (actions, window)
}

fn present(window: &mut VisualTestContext, selector: &str) -> bool {
    support::bounds(window, selector.to_owned()).is_some()
}

#[test]
fn loaded_profiles_render_every_control() {
    let mut cx = TestAppContext::single();
    let (_, window) = mount(&mut cx, host());
    for selector in [
        WORKER_PANEL_SELECTOR,
        WORKER_PROFILE_SELECTOR,
        WORKER_INPUT_SELECTOR,
        WORKER_LAUNCH_SELECTOR,
    ] {
        assert!(present(window, selector), "{selector}");
    }
    assert!(!present(window, WORKER_EMPTY_SELECTOR));
    assert!(!present(window, WORKER_UNAVAILABLE_SELECTOR));
    assert!(!present(window, WORKER_LOGS_SELECTOR));
}

#[test]
fn empty_state_shows_only_once_loading_settled_without_failure() {
    let cases = [(false, false, true), (true, false, false), (false, true, false)];
    for (loading, load_failed, expect_empty) in cases {
        let mut cx = TestAppContext::single();
        let panel = PanelHost { profiles: Vec::new(), loading, load_failed, ..host() };
        let (_, window) = mount(&mut cx, panel);
        assert_eq!(present(window, WORKER_EMPTY_SELECTOR), expect_empty);
        assert!(!present(window, WORKER_PROFILE_SELECTOR));
        assert!(present(window, WORKER_PANEL_SELECTOR));
    }
    assert_eq!(cases.len(), 3);
}

#[test]
fn unavailable_notice_follows_bundle_status_and_failed_verification_hides_the_form() {
    for bundle in STATUSES {
        let mut cx = TestAppContext::single();
        let (_, window) = mount(&mut cx, PanelHost { bundle, ..host() });
        let available = bundle == ResourceBundleStatus::Available;
        let failed = bundle == ResourceBundleStatus::FailedVerification;
        assert_eq!(present(window, WORKER_UNAVAILABLE_SELECTOR), !available);
        assert_eq!(present(window, WORKER_LAUNCH_SELECTOR), !failed);
        assert_eq!(present(window, WORKER_EMPTY_SELECTOR), false);
    }
    assert_eq!(STATUSES.len(), 4);
}

#[test]
fn controls_dispatch_their_actions() {
    let mut cx = TestAppContext::single();
    let (actions, window) = mount(&mut cx, host());
    support::click(window, WORKER_PROFILE_SELECTOR.to_owned());
    support::click(window, WORKER_INPUT_SELECTOR.to_owned());
    support::click(window, WORKER_LAUNCH_SELECTOR.to_owned());
    let expected = vec![WorkerAction::CycleProfile, WorkerAction::FocusInput, WorkerAction::Launch];
    assert_eq!(*actions.borrow(), expected);
}

#[test]
fn pending_or_blocked_panels_ignore_every_control() {
    for (pending, blocked) in [(true, false), (false, true), (true, true)] {
        let mut cx = TestAppContext::single();
        let (actions, window) = mount(&mut cx, PanelHost { pending, blocked, ..host() });
        support::click(window, WORKER_PROFILE_SELECTOR.to_owned());
        support::click(window, WORKER_INPUT_SELECTOR.to_owned());
        support::click(window, WORKER_LAUNCH_SELECTOR.to_owned());
        assert!(actions.borrow().is_empty());
    }
}

#[test]
fn launch_is_inert_until_launchable() {
    let mut cx = TestAppContext::single();
    let (actions, window) = mount(&mut cx, PanelHost { launchable: false, ..host() });
    support::click(window, WORKER_LAUNCH_SELECTOR.to_owned());
    assert!(actions.borrow().is_empty());
}

#[test]
fn logs_render_only_with_a_run() {
    let mut cx = TestAppContext::single();
    let (_, window) = mount(&mut cx, PanelHost { run: Some(running()), ..host() });
    assert!(present(window, WORKER_LOGS_SELECTOR));
}

#[test]
fn open_consent_dialog_declines_through_the_handler() {
    let mut cx = TestAppContext::single();
    let (actions, window) = mount(&mut cx, PanelHost { consent_open: true, ..host() });
    assert!(present(window, CONSENT_DIALOG_SELECTOR));
    support::click(window, CONSENT_DECLINE_SELECTOR.to_owned());
    assert_eq!(*actions.borrow(), vec![WorkerAction::DeclineConsent]);
}

#[test]
fn closed_consent_dialog_is_absent() {
    let mut cx = TestAppContext::single();
    let (_, window) = mount(&mut cx, host());
    assert!(!present(window, CONSENT_DIALOG_SELECTOR));
}

#[test]
fn profile_failures_reach_the_message_centre_once_per_endpoint() {
    let mut cx = TestAppContext::single();
    let messages: Entity<MessageCentre> = cx.new(|_| MessageCentre::new());
    for endpoint in [ENDPOINT, ENDPOINT, OTHER_ENDPOINT] {
        messages.update(&mut cx, |messages, cx| {
            report_profiles_failure(messages, endpoint, "refused", cx);
        });
    }
    let distinct = 2;
    messages.read_with(&cx, |messages, _| {
        assert_eq!(messages.entries().len(), distinct);
        assert!(
            messages
                .entries()
                .iter()
                .all(|entry| entry.detail.as_ref().is_some_and(|detail| detail == "refused"))
        );
    });
}

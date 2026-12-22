use std::sync::Arc;

use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_gpui::element_ids::{
    SPACE_DIALOG_CANCEL_ID, SPACE_DIALOG_CONFIRM_ID, SPACE_DIALOG_SELECTOR, SPACE_DIALOG_SUBMIT_ID,
    SPACE_FINGERPRINT_SELECTOR,
};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{SpaceAction, SpaceDialog, SpaceStep};
use gitvane_gpui::space_backend::SpaceBackend;
use gitvane_gpui::views::SpacesView;
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use providers::gitvane_account::{OsGitVaneAccountStore, RelayClient, RelayOrigin};
use providers::transport::ReqwestTransport;
use team_docs::Zeroizing;
use tokio::runtime::Runtime;
use workspace_runtime::live_spaces::LiveSpaces;
use workspace_runtime::team_identity::local_device;

use crate::click_support::click;
use crate::memory_key_vault::memory_vault;
use crate::support;
use crate::wait_support::block_until;

const UNUSED_ORIGIN: &str = "http://127.0.0.1:1/";
const LABEL: &str = "test laptop";
const TYPED_CODE: &str = "admission-code-never-live";

struct Mounted<'a> {
    _directory: tempfile::TempDir,
    view: Entity<SpacesView>,
    messages: Entity<MessageCentre>,
    cx: &'a mut VisualTestContext,
}

fn mount<'a>(cx: &'a mut TestAppContext, tokio: &Runtime) -> Mounted<'a> {
    let directory = tempfile::tempdir().expect("directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let origin = RelayOrigin::parse(UNUSED_ORIGIN).expect("origin");
    let transport = Arc::new(ReqwestTransport::oauth_loopback_fixture().expect("transport"));
    let accounts = OsGitVaneAccountStore::new(&origin);
    let vault = memory_vault();
    let client = RelayClient::new(transport, origin);
    let relay = Arc::new(GitVaneAccountRelay::with_key_vault(client, accounts, Arc::clone(&vault)));
    let live = LiveSpaces::new(Arc::clone(&store), vault);
    let backend = SpaceBackend::new(tokio.handle().clone(), relay, store, live);
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    cx.update(gpui_component::init);
    let shown = messages.clone();
    let (view, cx) = cx.add_window_view(move |_, cx| SpacesView::new(backend, jobs, shown, cx));
    Mounted { _directory: directory, view, messages, cx }
}

impl Mounted<'_> {
    fn act(&mut self, action: SpaceAction) {
        self.view.update(self.cx, |view, cx| view.act(action, cx));
        support::redraw(self.cx);
    }

    fn click(&mut self, selector: &str) {
        click(self.cx, selector.to_owned());
        support::redraw(self.cx);
    }

    fn dialog<T>(&mut self, read: impl FnOnce(&SpaceDialog) -> T) -> Option<T> {
        self.view.read_with(self.cx, |view, _| view.dialog().map(read))
    }

    fn present(&mut self, selector: &str) -> bool {
        support::bounds(self.cx, selector.to_owned()).is_some()
    }
}

#[test]
fn joining_shows_the_inviter_fingerprint_and_waits_for_the_comparison() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio);
    let inviter = local_device(memory_vault().as_ref()).expect("inviter").device_id();
    mounted.act(SpaceAction::Open(SpaceStep::JoinConfirm { inviter, replaces_stored: false }));
    assert!(mounted.present(SPACE_FINGERPRINT_SELECTOR));
    assert_eq!(mounted.dialog(SpaceDialog::can_submit), Some(false));
    mounted.click(SPACE_DIALOG_CONFIRM_ID);
    assert_eq!(mounted.dialog(SpaceDialog::can_submit), Some(true));
}

#[test]
fn closing_the_dialog_drops_the_shown_and_the_typed_code() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio);
    mounted.act(SpaceAction::Open(SpaceStep::JoinName));
    mounted.act(SpaceAction::Edit(Zeroizing::new(LABEL.to_owned())));
    mounted.click(SPACE_DIALOG_SUBMIT_ID);
    let background = mounted.cx.executor();
    let foreground = mounted.cx.foreground_executor().clone();
    block_until(&background, &foreground, "the device code", || {
        mounted.dialog(|dialog| dialog.shown_code().is_some()) == Some(true)
    });
    mounted.act(SpaceAction::Edit(Zeroizing::new(TYPED_CODE.to_owned())));
    assert_eq!(mounted.dialog(|dialog| dialog.text() == TYPED_CODE), Some(true));
    mounted.click(SPACE_DIALOG_CANCEL_ID);
    assert!(!mounted.present(SPACE_DIALOG_SELECTOR));
    assert!(mounted.dialog(|_| ()).is_none());
    mounted.act(SpaceAction::Open(SpaceStep::JoinName));
    let empty = |dialog: &SpaceDialog| dialog.text().is_empty() && dialog.shown_code().is_none();
    assert_eq!(mounted.dialog(empty), Some(true));
    assert!(mounted.messages.read_with(mounted.cx, |messages, _| messages.entries().is_empty()));
}

use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    SECRET_SAVE_SELECTOR, SECRET_SAVE_SUBMIT_ID, SPACE_DIALOG_CANCEL_ID, SPACE_DIALOG_CODE_ID,
    SPACE_DIALOG_CONFIRM_ID, SPACE_DIALOG_SELECTOR, SPACE_DIALOG_SUBMIT_ID,
    SPACE_FINGERPRINT_SELECTOR, secret_save_button_id,
};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{SpaceAction, SpaceDialog, SpaceStep};
use gitvane_gpui::space_backend::SpaceBackend;
use gitvane_gpui::theme::SECRET_FIELD_CLIPBOARD_CLEAR_DELAY;
use gitvane_gpui::views::SpacesView;
use gpui::{AppContext, ClipboardItem, Entity, TestAppContext, VisualTestContext};
use providers::gitvane_account::{OsGitVaneAccountStore, RelayClient, RelayOrigin};
use providers::transport::{ReqwestTransport, TransportConfig};
use shared_errors::PasswordManagerError;
use team_docs::{AdmissionCode, RecordId, SpaceId, Zeroizing};
use test_support::FakeOp;
use tokio::runtime::Runtime;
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
    jobs: Entity<BackgroundJobs>,
    cx: &'a mut VisualTestContext,
}

fn mount<'a>(cx: &'a mut TestAppContext, tokio: &Runtime) -> Mounted<'a> {
    mount_with_programs(cx, tokio, Vec::new())
}

fn mount_with_programs<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    directories: Vec<PathBuf>,
) -> Mounted<'a> {
    let directory = tempfile::tempdir().expect("directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let origin = RelayOrigin::parse(UNUSED_ORIGIN).expect("origin");
    let transport = Arc::new(ReqwestTransport::new(TransportConfig::default()).expect("transport"));
    let accounts = OsGitVaneAccountStore::new(&origin);
    let vault = memory_vault();
    let client = RelayClient::new(transport, origin);
    let relay = Arc::new(GitVaneAccountRelay::with_key_vault(client, accounts, Arc::clone(&vault)));
    let backend = SpaceBackend::new(tokio.handle().clone(), relay, store, vault, directories);
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    cx.update(gpui_component::init);
    let (shown, tracked) = (messages.clone(), jobs.clone());
    let (view, cx) = cx.add_window_view(move |_, cx| SpacesView::new(backend, tracked, shown, cx));
    Mounted { _directory: directory, view, messages, jobs, cx }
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

    fn wait_for_jobs(&mut self, started: u64) {
        let background = self.cx.executor();
        let foreground = self.cx.foreground_executor().clone();
        block_until(&background, &foreground, "the 1Password jobs", || {
            self.jobs.read_with(self.cx, |jobs, _| {
                jobs.started_count() == started && jobs.active_count() == 0
            })
        });
        support::redraw(self.cx);
    }

    fn clipboard_text(&mut self) -> Option<String> {
        self.cx.read_from_clipboard().and_then(|item| item.text())
    }
}

fn mount_with_own_code<'a>(cx: &'a mut TestAppContext, tokio: &Runtime) -> Mounted<'a> {
    let mut mounted = mount(cx, tokio);
    mounted.act(SpaceAction::Open(SpaceStep::JoinName));
    mounted.act(SpaceAction::Edit(Zeroizing::new(LABEL.to_owned())));
    mounted.click(SPACE_DIALOG_SUBMIT_ID);
    let background = mounted.cx.executor();
    let foreground = mounted.cx.foreground_executor().clone();
    block_until(&background, &foreground, "the device code", || {
        mounted.dialog(|dialog| dialog.shown_code().is_some()) == Some(true)
    });
    mounted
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
    assert_eq!(mounted.dialog(|dialog| dialog.text.as_str() == TYPED_CODE), Some(true));
    mounted.click(SPACE_DIALOG_CANCEL_ID);
    assert!(!mounted.present(SPACE_DIALOG_SELECTOR));
    assert!(mounted.dialog(|_| ()).is_none());
    mounted.act(SpaceAction::Open(SpaceStep::JoinName));
    let empty = |dialog: &SpaceDialog| dialog.text.is_empty() && dialog.shown_code().is_none();
    assert_eq!(mounted.dialog(empty), Some(true));
    assert!(mounted.messages.read_with(mounted.cx, |messages, _| messages.entries().is_empty()));
}

#[test]
fn the_own_code_stays_hidden_until_revealed() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount_with_own_code(&mut cx, &tokio);
    assert!(mounted.present(&format!("{SPACE_DIALOG_CODE_ID}-mask")));
    assert!(!mounted.present(&format!("{SPACE_DIALOG_CODE_ID}-value")));
    mounted.click(&format!("{SPACE_DIALOG_CODE_ID}-reveal"));
    assert!(mounted.present(&format!("{SPACE_DIALOG_CODE_ID}-value")));
    assert!(!mounted.present(&format!("{SPACE_DIALOG_CODE_ID}-mask")));
}

#[test]
fn copying_the_hidden_code_marks_the_clipboard_and_clears_it_after_the_delay() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount_with_own_code(&mut cx, &tokio);
    let code = mounted.dialog(|dialog| dialog.shown_code().expect("code").to_string());
    mounted.click(&format!("{SPACE_DIALOG_CODE_ID}-copy"));
    assert_eq!(mounted.clipboard_text(), code);
    mounted.cx.executor().advance_clock(SECRET_FIELD_CLIPBOARD_CLEAR_DELAY);
    mounted.cx.run_until_parked();
    assert_eq!(mounted.clipboard_text(), None);
}

#[test]
fn a_pasted_admission_code_leaves_the_clipboard_once_it_is_used() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount_with_own_code(&mut cx, &tokio);
    let space = SpaceId::from_bytes([7; 16]);
    let record = RecordId::from_bytes([1; 32]);
    let code = AdmissionCode::new("https://relay.example", space, record, None)
        .expect("code")
        .encode()
        .expect("encoded");
    mounted.cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
    mounted.act(SpaceAction::Edit(code));
    mounted.click(SPACE_DIALOG_SUBMIT_ID);
    assert_eq!(mounted.clipboard_text(), None);
}

#[test]
fn a_later_copy_is_not_cleared_early_by_an_earlier_copys_timer() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount_with_own_code(&mut cx, &tokio);
    mounted.click(&format!("{SPACE_DIALOG_CODE_ID}-copy"));
    let other = "unrelated clipboard contents".to_owned();
    mounted.cx.write_to_clipboard(ClipboardItem::new_string(other.clone()));
    mounted.cx.executor().advance_clock(SECRET_FIELD_CLIPBOARD_CLEAR_DELAY);
    mounted.cx.run_until_parked();
    assert_eq!(mounted.clipboard_text(), Some(other));
}

#[test]
fn the_recovery_code_counts_as_saved_only_after_1password_confirms() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let op = FakeOp::default();
    let mut mounted = mount_with_programs(&mut cx, &tokio, vec![op.directory()]);
    let (space, code) = (SpaceId::from_bytes([7; 16]), Zeroizing::new(TYPED_CODE.to_owned()));
    mounted.act(SpaceAction::Open(SpaceStep::RecoveryCode { space, code, forced: false }));
    let save = secret_save_button_id(SPACE_DIALOG_CODE_ID).to_string();
    let background = mounted.cx.executor();
    let foreground = mounted.cx.foreground_executor().clone();
    block_until(&background, &foreground, "the save button", || {
        support::draw(mounted.cx);
        mounted.present(&save)
    });
    assert!(!op.has("arguments"));

    mounted.click(&save);
    mounted.wait_for_jobs(2);
    op.write("saved.refusal", "authorization prompt dismissed, please try again");
    mounted.click(SECRET_SAVE_SUBMIT_ID);
    mounted.wait_for_jobs(3);
    assert!(mounted.present(SECRET_SAVE_SELECTOR));
    assert_eq!(mounted.dialog(|dialog| dialog.confirmed), Some(false));
    let shown = mounted.messages.read_with(mounted.cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.clone()).collect::<Vec<_>>()
    });
    let declined = copy::secret_save_refused(
        copy::SECRET_SAVE_FAILED.as_str(),
        PasswordManagerError::Declined,
    );
    assert_eq!(shown, [declined]);

    op.remove("saved.refusal");
    mounted.click(SECRET_SAVE_SUBMIT_ID);
    mounted.wait_for_jobs(4);
    assert!(!mounted.present(SECRET_SAVE_SELECTOR));
    assert!(mounted.present(SPACE_DIALOG_SELECTOR));
    assert_eq!(mounted.dialog(|dialog| dialog.confirmed), Some(true));
    assert!(op.recorded("input").contains(TYPED_CODE));
}

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use gitvane_core::app_install::{
    BundleTools, InstallBlock, MacTools, StagedUpdate, UPDATES_DIRECTORY, UpdateNotice,
    UpdateRequest, download_update, install_place, keep_notice, require_no_other_program,
    require_no_runs, stage_update, swap_update, take_notice,
};
use gitvane_core::app_update::{
    AvailableUpdate, UpdateCheck, automatic_check, awaits_stable, change_update_preferences,
    check_due, check_for_update, fits_channel, release_address, saved_update_preferences,
    set_automatic_check, update_channel,
};
use gitvane_core::cli_link::{
    CLI_LINK_FOLDERS, CliLink, cli_link, remove_cli_link, set_up_cli_link,
};
use gpui::prelude::*;
use gpui::{
    AnyWindowHandle, App, AsyncApp, Context, Div, Entity, Global, Render, SharedString, WeakEntity,
    Window, div,
};
use providers::app_releases::ReleaseSource;
use shared_errors::{Error, Result};
use shared_types::app_update::{AppUpdatePreferences, UpdateChannel, VersionCheckSettings};
use store::SqlStore;
use tokio::runtime::Handle;
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::blocking::run_blocking;

use super::external_browser::open_external;
use crate::atoms::ActionHandler;
use crate::clipboard::copy_to_clipboard;
use crate::copy;
use crate::jobs::{BackgroundJobs, JobCanceller, JobTracking, is_cancelled, spawn_tracked_with};
use crate::messages::{MessageCentre, MessageSeverity, failure_detail};
use crate::model::times::{epoch_seconds, relative_long};
use crate::molecules::DialogFocus;
use crate::organisms::{
    ReleaseSettings, UpdateAction, UpdateSettings, update_dialog, update_settings,
};
use crate::quit::QuitApplication;
use crate::runtime::{RuntimeFuture, run_on};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckTrigger {
    Scheduled,
    Manual,
}

pub struct AppUpdates {
    tag: Option<&'static str>,
    store: Arc<SqlStore>,
    handle: Handle,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    preferences: AppUpdatePreferences,
    automatic: bool,
    last_attempt: Option<SystemTime>,
    found: Option<AvailableUpdate>,
    outcome: Option<&'static str>,
    checking: bool,
    place: std::result::Result<PathBuf, InstallBlock>,
    installing: bool,
    open: bool,
    focus: DialogFocus,
    cli_link: Option<CliLink>,
    linking: bool,
}

impl AppUpdates {
    pub fn new(
        tag: Option<&'static str>,
        store: Arc<SqlStore>,
        handle: Handle,
        jobs: Entity<BackgroundJobs>,
        messages: Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut updates = Self {
            tag,
            store,
            handle,
            jobs,
            messages,
            preferences: AppUpdatePreferences::default(),
            automatic: VersionCheckSettings::default().automatic,
            last_attempt: None,
            found: None,
            outcome: None,
            checking: false,
            place: match std::env::current_exe() {
                Ok(executable) => install_place(&executable),
                Err(_) => Err(InstallBlock::NotABundle),
            },
            installing: false,
            open: false,
            focus: DialogFocus::new(cx),
            cli_link: None,
            linking: false,
        };
        updates.read_saved(cx);
        updates.read_cli_link(cx);
        if tag.is_some() {
            Self::schedule(cx);
        }
        updates
    }

    fn read_saved(&mut self, cx: &mut Context<Self>) {
        match saved_update_preferences(&self.store) {
            Ok(saved) => self.preferences = saved,
            Err(error) => self.report_store(error.to_string(), cx),
        }
        match automatic_check(&self.store) {
            Ok(automatic) => self.automatic = automatic,
            Err(error) => {
                self.automatic = false;
                self.report_store(error.to_string(), cx);
            }
        }
    }

    pub fn read_cli_link(&mut self, cx: &mut Context<Self>) {
        if cfg!(target_os = "macos") {
            self.cli_link_work(None, || Ok(()), cx);
        }
    }

    fn cli_link_work(
        &mut self,
        done: Option<&'static str>,
        change: impl FnOnce() -> Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let read = run_blocking("cli_link", move || {
            let changed = change();
            let executable = current_executable()?;
            Ok((changed, cli_link(&executable, &cli_link_folders())?))
        });
        spawn_tracked_with(
            self.jobs.clone(),
            self.messages.clone(),
            None,
            JobTracking::routine(),
            run_on(&self.handle, read),
            cx,
            move |updates, read, cx| updates.apply_cli_link(done, read, cx),
        );
    }

    fn apply_cli_link(
        &mut self,
        done: Option<&'static str>,
        read: Result<(Result<()>, Option<CliLink>)>,
        cx: &mut Context<Self>,
    ) {
        if done.is_some() {
            self.linking = false;
        }
        let changed = read.and_then(|(changed, link)| {
            self.cli_link = link;
            changed
        });
        self.messages.update(cx, |messages, cx| match (changed, done) {
            (Err(error), _) => messages.push_error(copy::CLI_LINK_FAILED, &error, cx),
            (Ok(()), Some(done)) => {
                messages.push_severity(MessageSeverity::Info, done, None, None, cx)
            }
            (Ok(()), None) => {}
        });
    }

    fn change_cli_link(
        &mut self,
        done: &'static str,
        change: impl FnOnce() -> Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self.linking {
            self.linking = true;
            self.cli_link_work(Some(done), change, cx);
            cx.notify();
        }
    }

    pub fn set_automatic(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if self.automatic != automatic {
            self.automatic = automatic;
            cx.notify();
        }
    }

    fn write_automatic(&mut self, automatic: bool, cx: &mut Context<Self>) {
        match set_automatic_check(&self.store, automatic) {
            Ok(written) => self.set_automatic(written, cx),
            Err(error) => self.report_store(error.to_string(), cx),
        }
    }

    fn channel(&self) -> Option<UpdateChannel> {
        self.tag.map(|tag| update_channel(self.preferences.channel, tag))
    }

    fn choose_channel(&mut self, channel: UpdateChannel, cx: &mut Context<Self>) {
        if self.channel() == Some(channel) {
            return;
        }
        self.save(|preferences| preferences.channel = Some(channel), cx);
        self.outcome = None;
        if self.automatic && self.channel() == Some(channel) {
            self.check(CheckTrigger::Manual, cx);
        }
    }

    fn schedule(cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(theme::UPDATE_CHECK_FIRST_DELAY).await;
            while let Some(updates) = this.upgrade() {
                updates.update(cx, |updates, cx| updates.check_when_due(cx));
                drop(updates);
                cx.background_executor().timer(theme::UPDATE_CHECK_WAKE_INTERVAL).await;
            }
        })
        .detach();
    }

    fn check_when_due(&mut self, cx: &mut Context<Self>) {
        if !check_due(self.last_attempt, SystemTime::now(), theme::UPDATE_CHECK_INTERVAL) {
            return;
        }
        self.read_saved(cx);
        if self.automatic {
            self.check(CheckTrigger::Scheduled, cx);
        }
    }

    fn check(&mut self, trigger: CheckTrigger, cx: &mut Context<Self>) {
        let (Some(tag), Some(channel), false) = (self.tag, self.channel(), self.checking) else {
            return;
        };
        self.checking = true;
        self.last_attempt = Some(SystemTime::now());
        let request = run_on(&self.handle, async move { check_for_update(tag, channel).await });
        let work = async move {
            match (request.await, trigger) {
                (Ok(check), _) => Ok(Some(check)),
                (Err(error), CheckTrigger::Scheduled) => {
                    tracing::info!(%error, "scheduled version check failed");
                    Ok(None)
                }
                (Err(error), CheckTrigger::Manual) => Err(error),
            }
        };
        let tracking = match trigger {
            CheckTrigger::Scheduled => JobTracking::routine(),
            CheckTrigger::Manual => JobTracking::finished(),
        };
        spawn_tracked_with(
            self.jobs.clone(),
            self.messages.clone(),
            Some(copy::JOB_CHECKING_UPDATE),
            tracking,
            work,
            cx,
            move |updates, checked, cx| updates.apply(channel, checked, cx),
        );
        cx.notify();
    }

    fn apply(
        &mut self,
        asked: UpdateChannel,
        checked: Result<Option<UpdateCheck>>,
        cx: &mut Context<Self>,
    ) {
        self.checking = false;
        if Some(asked) != self.channel() {
            if self.automatic {
                self.check(CheckTrigger::Manual, cx);
            }
            cx.notify();
            return;
        }
        match checked {
            Ok(Some(check)) => {
                let (found, outcome) = match check {
                    UpdateCheck::Available(update) => (Some(update), None),
                    UpdateCheck::UpToDate => (None, Some(copy::UPDATE_UP_TO_DATE)),
                    UpdateCheck::NotPublished => (None, Some(copy::UPDATE_NOT_PUBLISHED)),
                };
                self.found = found;
                self.outcome = outcome;
                let now = epoch_seconds(SystemTime::now());
                self.save(|preferences| preferences.last_checked = Some(now), cx);
            }
            Ok(None) => {}
            Err(error) => {
                self.outcome = Some(copy::UPDATE_CHECK_FAILED_LINE);
                let detail = failure_detail(&error);
                self.messages.update(cx, |messages, cx| {
                    messages.push(copy::UPDATE_CHECK_FAILED, Some(detail), cx)
                });
            }
        }
        cx.notify();
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        let version = self.fitting().map(|update| update.version.clone());
        let busy = self.installing || cx.has_global::<PendingInstall>();
        let (Ok(app), Some(version), Some(tag), false) =
            (self.place.clone(), version, self.tag, busy)
        else {
            return;
        };
        let data = match app_data_dir() {
            Ok(directory) => directory,
            Err(error) => return self.report_install(&error, cx),
        };
        let work = data.join(UPDATES_DIRECTORY);
        let request = UpdateRequest { work, app, version, installed_tag: tag.to_owned() };
        self.installing = true;
        self.open = false;
        let window = cx.active_window();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let stopped = Arc::clone(&cancelled);
        let canceller: JobCanceller = Rc::new(move |_, _| stop.store(true, Ordering::SeqCst));
        let store = data.clone();
        let staging = run_on(&self.handle, async move {
            download_update(&ReleaseSource::github(), &request, &cancelled).await?;
            run_blocking("app_update_stage", move || {
                let staged = stage_update(&MacTools, request)?;
                require_no_runs(&store)?;
                require_no_other_program(&MacTools, &store, std::process::id())?;
                Ok(staged)
            })
            .await
        });
        spawn_tracked_with(
            self.jobs.clone(),
            self.messages.clone(),
            Some(copy::JOB_DOWNLOADING_UPDATE),
            JobTracking { canceller: Some(canceller), ..JobTracking::finished() },
            staging,
            cx,
            move |updates, staged, cx| match stopped.load(Ordering::SeqCst) {
                true => updates.stop_install(staged, cx),
                false => updates.restart_into(staged, data, window, cx),
            },
        );
        cx.notify();
    }

    fn stop_install(&mut self, staged: Result<StagedUpdate>, cx: &mut Context<Self>) {
        self.handle.spawn_blocking(move || drop(staged));
        self.installing = false;
        cx.notify();
    }

    fn restart_into(
        &mut self,
        staged: Result<StagedUpdate>,
        data: PathBuf,
        window: Option<AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) {
        self.installing = false;
        match staged {
            Ok(update) => {
                cx.set_global(PendingInstall { update, data, handle: self.handle.clone() });
                let asked = window.map(|window| {
                    window.update(cx, |_, window, cx| {
                        window.dispatch_action(Box::new(QuitApplication), cx)
                    })
                });
                if !matches!(asked, Some(Ok(()))) {
                    withdraw_install(cx);
                }
            }
            Err(error) if is_cancelled(&error) => {}
            Err(error) => self.report_install(&error, cx),
        }
        cx.notify();
    }

    fn report_install(&mut self, error: &Error, cx: &mut Context<Self>) {
        let detail = failure_detail(error);
        self.messages.update(cx, |messages, cx| {
            messages.push(copy::UPDATE_INSTALL_FAILED, Some(detail), cx)
        });
    }

    fn save(&mut self, change: impl FnOnce(&mut AppUpdatePreferences), cx: &mut Context<Self>) {
        match change_update_preferences(&self.store, change) {
            Ok(saved) => self.preferences = saved,
            Err(error) => self.report_store(error.to_string(), cx),
        }
        cx.notify();
    }

    fn report_store(&mut self, detail: String, cx: &mut Context<Self>) {
        self.messages
            .update(cx, |messages, cx| messages.push(copy::UPDATE_STORE_FAILED, Some(detail), cx));
    }

    fn fitting(&self) -> Option<&AvailableUpdate> {
        let channel = self.channel()?;
        self.found.as_ref().filter(|update| fits_channel(update, channel))
    }

    fn offered(&self) -> Option<&AvailableUpdate> {
        let skipped = self.preferences.skipped_version.as_ref();
        self.fitting().filter(|update| skipped != Some(&update.version))
    }

    pub fn chip_label(&self) -> Option<SharedString> {
        self.offered().map(|update| copy::update_available(&update.version).into())
    }

    pub fn open_dialog(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        cx.notify();
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    fn skip(&mut self, cx: &mut Context<Self>) {
        if let Some(version) = self.found.as_ref().map(|update| update.version.clone()) {
            self.save(|preferences| preferences.skipped_version = Some(version), cx);
        }
        self.close_dialog(cx);
    }

    fn open_address(&mut self, address: &str, cx: &mut Context<Self>) {
        let url = release_address(address);
        open_external(Ok(url), copy::UPDATE_OPEN_FAILED, &self.messages, None, cx);
    }

    fn status_line(&self) -> String {
        if self.checking {
            return copy::UPDATE_CHECKING.to_owned();
        }
        let found = self.fitting().map(|update| copy::update_available(&update.version));
        let outcome = found.as_deref().or(self.outcome);
        let last_checked = self.preferences.last_checked;
        match (last_checked, outcome) {
            (Some(stamp), outcome) => {
                let age = relative_long(epoch_seconds(SystemTime::now()), stamp);
                copy::update_last_checked(&age, outcome)
            }
            (None, Some(outcome)) => outcome.to_owned(),
            (None, None) => copy::UPDATE_NEVER_CHECKED.to_owned(),
        }
    }

    fn action_handler(cx: &mut Context<Self>) -> ActionHandler<UpdateAction> {
        let entity = cx.entity();
        Rc::new(move |action, cx: &mut App| {
            entity.update(cx, |updates, cx| updates.run(action, cx))
        })
    }

    fn run(&mut self, action: UpdateAction, cx: &mut Context<Self>) {
        match action {
            UpdateAction::SetAutomatic(automatic) => self.write_automatic(automatic, cx),
            UpdateAction::SetChannel(channel) => self.choose_channel(channel, cx),
            UpdateAction::Install => self.install(cx),
            UpdateAction::CheckNow => {
                self.read_saved(cx);
                self.check(CheckTrigger::Manual, cx);
            }
            UpdateAction::Open(address) => self.open_address(&address, cx),
            UpdateAction::CopyCommand(command) => {
                copy_to_clipboard(command, copy::COPIED_COMMAND, cx)
            }
            UpdateAction::SetUpCli => {
                let set_up =
                    || set_up_cli_link(&current_executable()?, &cli_link_folders()).map(drop);
                self.change_cli_link(copy::CLI_LINK_DONE, set_up, cx);
            }
            UpdateAction::RemoveCli(at) => {
                let remove = move || remove_cli_link(&at);
                self.change_cli_link(copy::CLI_LINK_REMOVED, remove, cx);
            }
            UpdateAction::Skip => self.skip(cx),
            UpdateAction::Close => self.close_dialog(cx),
        }
    }

    pub fn settings_section(&mut self, cx: &mut Context<Self>) -> Div {
        let release = self.tag.zip(self.channel()).map(|(tag, channel)| ReleaseSettings {
            automatic: self.automatic,
            channel,
            waits_for_stable: awaits_stable(channel, tag) && self.fitting().is_none(),
            checking: self.checking,
            status: self.status_line().into(),
        });
        let state =
            UpdateSettings { release, cli_link: self.cli_link.clone(), linking: self.linking };
        update_settings(state, &Self::action_handler(cx))
    }
}

fn current_executable() -> Result<PathBuf> {
    std::env::current_exe().map_err(|error| Error::Validation { reason: error.to_string() })
}

fn cli_link_folders() -> Vec<PathBuf> {
    CLI_LINK_FOLDERS.map(PathBuf::from).to_vec()
}

impl Render for AppUpdates {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.fitting().cloned().filter(|_| self.open);
        self.focus.follow_inside(shown.is_some(), window, cx);
        let Some(update) = shown else {
            return div().into_any_element();
        };
        let install = self.place.as_ref().map(|_| ()).map_err(|block| *block);
        update_dialog(&update, install, &self.focus.trap, &Self::action_handler(cx))
    }
}

struct PendingInstall {
    update: StagedUpdate,
    data: PathBuf,
    handle: Handle,
}

impl Global for PendingInstall {}

pub fn withdraw_install(cx: &mut App) {
    if cx.has_global::<PendingInstall>() {
        let PendingInstall { update, handle, .. } = cx.remove_global::<PendingInstall>();
        handle.spawn_blocking(move || drop(update));
    }
}

pub fn pending_install_work(cx: &mut App) -> Option<RuntimeFuture<()>> {
    if !cx.has_global::<PendingInstall>() {
        return None;
    }
    let PendingInstall { update, data, handle } = cx.remove_global::<PendingInstall>();
    let install = run_blocking("app_update_swap", move || swap_and_relaunch(&data, update));
    Some(run_on(&handle, install))
}

fn swap_and_relaunch(data: &Path, update: StagedUpdate) -> Result<()> {
    let app = update.request.app.clone();
    if let Err(error) = swap_update(&MacTools, data, update, std::process::id()) {
        let notice = UpdateNotice::NotInstalled { detail: error.to_string() };
        if let Err(lost) = keep_notice(data, &notice) {
            tracing::error!(%error, %lost, "the failed update could not be recorded");
        }
    }
    MacTools.launch(&app)
}

pub fn report_install_outcome(data_dir: &Path, messages: &Entity<MessageCentre>, cx: &mut App) {
    let (title, detail) = match take_notice(data_dir) {
        Ok(None) => return,
        Ok(Some(UpdateNotice::DidNotStart { version })) => (copy::UPDATE_DID_NOT_START, version),
        Ok(Some(UpdateNotice::NotInstalled { detail })) => (copy::UPDATE_INSTALL_FAILED, detail),
        Err(error) => (copy::UPDATE_INSTALL_FAILED, error.to_string()),
    };
    messages.update(cx, |messages, cx| messages.push(title, Some(detail), cx));
}

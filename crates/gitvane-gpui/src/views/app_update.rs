use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use gitvane_core::app_update::{
    AvailableUpdate, UpdateCheck, automatic_check, awaits_stable, change_update_preferences,
    check_due, check_for_update, fits_channel, release_address, saved_update_preferences,
    set_automatic_check, update_channel,
};
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClipboardItem, Context, Div, Entity, Render, SharedString, WeakEntity, Window,
    div,
};
use shared_errors::Result;
use shared_types::app_update::{AppUpdatePreferences, UpdateChannel, VersionCheckSettings};
use store::SqlStore;
use tokio::runtime::Handle;

use super::external_browser::open_external;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::jobs::{BackgroundJobs, JobTracking, spawn_tracked_with};
use crate::messages::{MessageCentre, failure_detail};
use crate::model::times::{epoch_seconds, relative_long};
use crate::molecules::DialogFocus;
use crate::organisms::{UpdateAction, UpdateSettings, update_dialog, update_settings};
use crate::runtime::run_on;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckTrigger {
    Scheduled,
    Manual,
}

pub struct AppUpdates {
    tag: &'static str,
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
    open: bool,
    focus: DialogFocus,
}

impl AppUpdates {
    pub fn new(
        tag: &'static str,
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
            open: false,
            focus: DialogFocus::new(cx),
        };
        updates.read_saved(cx);
        Self::schedule(cx);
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

    fn channel(&self) -> UpdateChannel {
        update_channel(self.preferences.channel, self.tag)
    }

    fn choose_channel(&mut self, channel: UpdateChannel, cx: &mut Context<Self>) {
        if self.channel() == channel {
            return;
        }
        self.save(|preferences| preferences.channel = Some(channel), cx);
        self.outcome = None;
        if self.automatic && self.channel() == channel {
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
        if self.checking {
            return;
        }
        self.checking = true;
        self.last_attempt = Some(SystemTime::now());
        let tag = self.tag;
        let channel = self.channel();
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
        if asked != self.channel() {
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
        let channel = self.channel();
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
            UpdateAction::CheckNow => {
                self.read_saved(cx);
                self.check(CheckTrigger::Manual, cx);
            }
            UpdateAction::Open(address) => self.open_address(&address, cx),
            UpdateAction::CopyCommand(command) => {
                cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()))
            }
            UpdateAction::Skip => self.skip(cx),
            UpdateAction::Close => self.close_dialog(cx),
        }
    }

    pub fn settings_section(&mut self, cx: &mut Context<Self>) -> Div {
        let state = UpdateSettings {
            automatic: self.automatic,
            channel: self.channel(),
            waits_for_stable: awaits_stable(self.channel(), self.tag) && self.fitting().is_none(),
            checking: self.checking,
            status: self.status_line().into(),
        };
        update_settings(state, &Self::action_handler(cx))
    }
}

impl Render for AppUpdates {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.fitting().cloned().filter(|_| self.open);
        self.focus.follow_inside(shown.is_some(), window, cx);
        let Some(update) = shown else {
            return div().into_any_element();
        };
        update_dialog(&update, &self.focus.trap, &Self::action_handler(cx))
    }
}

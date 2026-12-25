use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use gitvane_core::app_update::{
    AvailableUpdate, NIX_UPDATE_COMMAND, UpdateCheck, check_due, check_for_update, release_address,
};
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClipboardItem, Context, Div, Entity, Render, SharedString, WeakEntity, Window,
    div,
};
use shared_errors::Result;
use shared_types::app_update::{AppUpdatePreferences, VersionCheckSettings};
use store::{SqlStore, get_app_settings, get_app_update_preferences, put_app_update_preferences};
use tokio::runtime::Handle;
use workspace_runtime::operational_settings::update_app_settings;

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
    preferences: Option<AppUpdatePreferences>,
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
            preferences: None,
            automatic: VersionCheckSettings::default().automatic,
            last_attempt: None,
            found: None,
            outcome: None,
            checking: false,
            open: false,
            focus: DialogFocus::new(cx),
        };
        match get_app_update_preferences(&updates.store) {
            Ok(Some(saved)) => updates.preferences = Some(saved),
            Ok(None) => updates.preferences = Some(AppUpdatePreferences::default()),
            Err(error) => updates.report_store(error.to_string(), cx),
        }
        updates.read_automatic(cx);
        Self::schedule(cx);
        updates
    }

    fn read_automatic(&mut self, cx: &mut Context<Self>) {
        match get_app_settings(&self.store) {
            Ok(Some(settings)) => self.automatic = settings.version_check.automatic,
            Ok(None) => self.automatic = VersionCheckSettings::default().automatic,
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
        let written = update_app_settings(&self.store, |settings| {
            settings.version_check.automatic = automatic;
            Ok(())
        });
        match written {
            Ok(settings) => self.set_automatic(settings.version_check.automatic, cx),
            Err(error) => self.report_store(error.to_string(), cx),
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
        self.read_automatic(cx);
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
        let request = run_on(&self.handle, async move { check_for_update(tag).await });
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
            |updates, checked, cx| updates.apply(checked, cx),
        );
        cx.notify();
    }

    fn apply(&mut self, checked: Result<Option<UpdateCheck>>, cx: &mut Context<Self>) {
        self.checking = false;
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
        let Some(mut preferences) = self.preferences.clone() else {
            self.report_store(copy::UPDATE_RECORD_UNREADABLE.to_owned(), cx);
            return;
        };
        change(&mut preferences);
        match put_app_update_preferences(&self.store, &preferences) {
            Ok(()) => self.preferences = Some(preferences),
            Err(error) => self.report_store(error.to_string(), cx),
        }
        cx.notify();
    }

    fn report_store(&mut self, detail: String, cx: &mut Context<Self>) {
        self.messages
            .update(cx, |messages, cx| messages.push(copy::UPDATE_STORE_FAILED, Some(detail), cx));
    }

    fn offered(&self) -> Option<&AvailableUpdate> {
        let skipped = self.preferences.as_ref().and_then(|saved| saved.skipped_version.as_ref());
        self.found.as_ref().filter(|update| skipped != Some(&update.version))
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
        let found = self.found.as_ref().map(|update| copy::update_available(&update.version));
        let outcome = found.as_deref().or(self.outcome);
        let last_checked = self.preferences.as_ref().and_then(|saved| saved.last_checked);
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
            UpdateAction::CheckNow => self.check(CheckTrigger::Manual, cx),
            UpdateAction::Open(address) => self.open_address(&address, cx),
            UpdateAction::CopyCommand => {
                cx.write_to_clipboard(ClipboardItem::new_string(NIX_UPDATE_COMMAND.to_owned()))
            }
            UpdateAction::Skip => self.skip(cx),
            UpdateAction::Close => self.close_dialog(cx),
        }
    }

    pub fn settings_section(&mut self, cx: &mut Context<Self>) -> Div {
        let state = UpdateSettings {
            automatic: self.automatic,
            checking: self.checking,
            status: self.status_line().into(),
        };
        update_settings(state, &Self::action_handler(cx))
    }
}

impl Render for AppUpdates {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.found.clone().filter(|_| self.open);
        self.focus.follow_inside(shown.is_some(), window, cx);
        let Some(update) = shown else {
            return div().into_any_element();
        };
        update_dialog(&update, &self.focus.trap, &Self::action_handler(cx))
    }
}

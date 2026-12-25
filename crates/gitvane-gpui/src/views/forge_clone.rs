use crate::molecules::content_layout as layout;
use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AsyncApp, Context, Entity, EventEmitter, ScrollHandle, Task, WeakEntity, Window, px};
use gpui_base::h_flex;
use shared_errors::Error;
use shared_types::remote_clone::RemoteCloneRequest;

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, dialog_panel, heading, muted_text, press,
    press_if, section_title,
};
use crate::copy;
use crate::element_ids::{
    FORGE_BACK_ID, FORGE_BROWSE_ID, FORGE_CLONE_SELECTED_ID, FORGE_CLOSE_ID, FORGE_DIALOG_SELECTOR,
    FORGE_NEXT_ID, FORGE_SKIP_ID,
};
use crate::jobs::{BackgroundJobs, tracked_view};
use crate::messages::{MessageCentre, MessageSeverity};
use crate::model::{ForgeAction, ForgeBrowser, WizardStep};
use crate::organisms::{ForgeRowMode, forge_repositories};
use crate::picker::{directory_options, picked_paths};
use crate::runtime::RepositoryRuntime;
use crate::theme;

pub enum ForgeCloneEvent {
    Close,
    ConnectAccount,
    Clone { requests: Vec<RemoteCloneRequest>, folder: String, account: Option<String> },
}

pub struct ForgeCloneView {
    runtime: RepositoryRuntime,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    browser: ForgeBrowser,
    wizard: Option<WizardStep>,
    folder: String,
    scroll: ScrollHandle,
    debounce: Option<Task<()>>,
    reported_paths: BTreeSet<String>,
}

tracked_view!(ForgeCloneView);

impl EventEmitter<ForgeCloneEvent> for ForgeCloneView {}

impl ForgeCloneView {
    pub fn new(
        runtime: RepositoryRuntime,
        jobs: Entity<BackgroundJobs>,
        messages: Entity<MessageCentre>,
        wizard: Option<WizardStep>,
        folder: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            runtime,
            jobs,
            messages,
            browser: ForgeBrowser::default(),
            wizard,
            folder,
            scroll: ScrollHandle::new(),
            debounce: None,
            reported_paths: BTreeSet::new(),
        };
        view.refresh_accounts(cx);
        view
    }

    pub fn refresh_accounts(&mut self, cx: &mut Context<Self>) {
        self.browser.begin_accounts();
        let loading = self.runtime.provider_accounts();
        self.spawn_tracked(copy::JOB_LOADING_ACCOUNTS, loading, cx, |view, outcome, cx| {
            match outcome {
                Ok(loaded) => {
                    for failure in &loaded.unavailable {
                        view.report(copy::ACCOUNTS_LOAD_FAILED, &failure.error, cx);
                    }
                    view.browser.set_accounts(loaded.accounts, !loaded.unavailable.is_empty());
                    view.query(false, cx);
                }
                Err(error) => {
                    view.browser.fail_accounts();
                    view.report(copy::ACCOUNTS_LOAD_FAILED, &error, cx);
                }
            }
        });
    }

    fn query(&mut self, more: bool, cx: &mut Context<Self>) {
        match self.browser.begin_query(more) {
            Ok(Some((generation, query))) => {
                let Some(connection) = self.browser.connection_id() else {
                    return;
                };
                let listing = self.runtime.forge_repositories(connection, query);
                self.spawn_tracked(
                    copy::JOB_LISTING_FORGE,
                    listing,
                    cx,
                    move |view, outcome, cx| match outcome {
                        Ok(page) => {
                            for failure in &page.unavailable_local_repositories {
                                if !view.reported_paths.insert(failure.path.clone()) {
                                    continue;
                                }
                                view.messages.update(cx, |messages, cx| {
                                    messages.push_severity(
                                        MessageSeverity::Warning,
                                        copy::FORGE_LOCAL_REPOSITORY_UNAVAILABLE,
                                        Some(format!("{}: {}", failure.path, failure.reason)),
                                        None,
                                        cx,
                                    )
                                });
                            }
                            view.browser.apply(generation, page);
                        }
                        Err(error) => {
                            view.browser.fail(generation);
                            view.report(copy::FORGE_LIST_FAILED, &error, cx);
                        }
                    },
                );
            }
            Ok(None) => {}
            Err(error) => self.report(copy::FORGE_LIST_FAILED, &error, cx),
        }
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if self.browser.accounts().is_empty() {
            self.refresh_accounts(cx);
        } else {
            self.query(false, cx);
        }
    }

    fn report(&self, summary: &'static str, error: &Error, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| messages.push_error(summary, error, cx));
    }

    fn debounced_query(&mut self, cx: &mut Context<Self>) {
        self.debounce = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(theme::FORGE_SEARCH_DEBOUNCE).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.query(false, cx));
            }
        }));
    }

    fn clone_one(&mut self, index: usize, cx: &mut Context<Self>) {
        match self.browser.request(index, &self.folder) {
            Some(Ok(request)) => self.emit_clone(vec![request], cx),
            Some(Err(error)) => self.report(copy::FORGE_CLONE_INVALID, &error, cx),
            None => {}
        }
    }

    fn clone_selected(&mut self, cx: &mut Context<Self>) {
        match self.browser.selected_requests(&self.folder) {
            Ok(requests) => {
                self.emit_clone(requests, cx);
                cx.emit(ForgeCloneEvent::Close);
            }
            Err(error) => self.report(copy::FORGE_CLONE_INVALID, &error, cx),
        }
    }

    fn emit_clone(&mut self, requests: Vec<RemoteCloneRequest>, cx: &mut Context<Self>) {
        cx.emit(ForgeCloneEvent::Clone {
            requests,
            folder: self.folder.clone(),
            account: self.browser.connection_id(),
        });
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(directory_options(copy::FORGE_BROWSE_PROMPT));
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let paths = picked_paths(picked, &messages, cx).await;
            if let (Some(view), Some(path)) = (this.upgrade(), paths.first()) {
                view.update(cx, |view, cx| {
                    view.folder = path.display().to_string();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn step(&mut self, step: Option<WizardStep>, cx: &mut Context<Self>) {
        self.wizard = step.or(self.wizard);
        cx.notify();
    }

    fn act(&mut self, action: ForgeAction, cx: &mut Context<Self>) {
        match action {
            ForgeAction::SelectAccount(index) => {
                self.browser.select_account(index);
                self.query(false, cx);
            }
            ForgeAction::Search(text) => {
                self.browser.set_search(text);
                self.debounced_query(cx);
            }
            ForgeAction::SelectOwner(owner) => {
                self.browser.select_owner(owner);
                self.query(false, cx);
            }
            ForgeAction::LoadMore => self.query(true, cx),
            ForgeAction::Retry => self.retry(cx),
            ForgeAction::Toggle(index) => self.browser.toggle(index),
            ForgeAction::CloneRow(index) => self.clone_one(index, cx),
            ForgeAction::Connect => cx.emit(ForgeCloneEvent::ConnectAccount),
            ForgeAction::Browse => self.browse(cx),
            ForgeAction::Next => self.step(self.wizard.and_then(WizardStep::next), cx),
            ForgeAction::Back => self.step(self.wizard.and_then(WizardStep::previous), cx),
            ForgeAction::Skip | ForgeAction::Close => cx.emit(ForgeCloneEvent::Close),
            ForgeAction::CloneSelected => self.clone_selected(cx),
        }
        cx.notify();
    }

    fn browser_panel(&self, on_action: &ActionHandler<ForgeAction>) -> gpui::Div {
        dialog_panel(theme::palette().border)
            .debug_selector(|| FORGE_DIALOG_SELECTOR.to_owned())
            .w(px(theme::FORGE_DIALOG_WIDTH_PX))
            .child(section_title(copy::FORGE_TITLE))
            .child(forge_repositories(
                &self.browser,
                ForgeRowMode::CloneEach,
                &self.scroll,
                on_action,
            ))
            .child(h_flex().justify_end().child(button(
                ButtonKind::Secondary,
                FORGE_CLOSE_ID,
                copy::FORGE_CLOSE,
                press(action_click(on_action, ForgeAction::Close)),
            )))
    }

    fn wizard_body(&self, step: WizardStep, on_action: &ActionHandler<ForgeAction>) -> gpui::Div {
        match step {
            WizardStep::Welcome => layout::column(layout::NORMAL)
                .child(heading(copy::WIZARD_WELCOME_TITLE))
                .child(muted_text(copy::WIZARD_WELCOME_BODY)),
            WizardStep::Connect => layout::column(layout::NORMAL)
                .child(heading(copy::WIZARD_CONNECT_TITLE))
                .child(muted_text(copy::WIZARD_CONNECT_BODY))
                .child(forge_repositories(
                    &self.browser,
                    ForgeRowMode::Connected,
                    &self.scroll,
                    on_action,
                )),
            WizardStep::Choose => layout::column(layout::NORMAL)
                .child(heading(copy::WIZARD_CHOOSE_TITLE))
                .child(forge_repositories(
                    &self.browser,
                    ForgeRowMode::SelectMany,
                    &self.scroll,
                    on_action,
                )),
            WizardStep::Destination => layout::column(layout::NORMAL)
                .child(heading(copy::WIZARD_DESTINATION_TITLE))
                .child(muted_text(format!(
                    "{} {}",
                    copy::FORGE_FOLDER,
                    copy::home_relative(&self.folder)
                )))
                .child(h_flex().child(button(
                    ButtonKind::Secondary,
                    FORGE_BROWSE_ID,
                    copy::CLONE_BROWSE,
                    press(action_click(on_action, ForgeAction::Browse)),
                ))),
        }
    }

    fn wizard_panel(&self, step: WizardStep, on_action: &ActionHandler<ForgeAction>) -> gpui::Div {
        let last = step.next().is_none();
        let forward = if last {
            button(
                ButtonKind::Primary,
                FORGE_CLONE_SELECTED_ID,
                copy::wizard_clone_selected(self.browser.selected_count()),
                press_if(
                    self.browser.selected_count() > 0,
                    action_click(on_action, ForgeAction::CloneSelected),
                ),
            )
        } else {
            button(
                ButtonKind::Primary,
                FORGE_NEXT_ID,
                copy::FORGE_NEXT,
                press(action_click(on_action, ForgeAction::Next)),
            )
        };
        dialog_panel(theme::palette().border)
            .debug_selector(|| FORGE_DIALOG_SELECTOR.to_owned())
            .w(px(theme::FORGE_DIALOG_WIDTH_PX))
            .child(self.wizard_body(step, on_action))
            .child(
                h_flex()
                    .justify_between()
                    .child(button(
                        ButtonKind::Ghost,
                        FORGE_SKIP_ID,
                        copy::FORGE_SKIP,
                        press(action_click(on_action, ForgeAction::Skip)),
                    ))
                    .child(
                        layout::inline(layout::NORMAL)
                            .children(step.previous().map(|_| {
                                button(
                                    ButtonKind::Secondary,
                                    FORGE_BACK_ID,
                                    copy::FORGE_BACK,
                                    press(action_click(on_action, ForgeAction::Back)),
                                )
                            }))
                            .child(forward),
                    ),
            )
    }
}

impl Render for ForgeCloneView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let on_action: ActionHandler<ForgeAction> =
            Rc::new(move |action, cx| view.update(cx, |view, cx| view.act(action, cx)));
        match self.wizard {
            Some(step) => self.wizard_panel(step, &on_action),
            None => self.browser_panel(&on_action),
        }
    }
}

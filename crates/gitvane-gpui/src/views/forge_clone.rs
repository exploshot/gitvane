use crate::molecules::content_layout as layout;
use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, AsyncApp, Context, Entity, EventEmitter, FocusHandle, ScrollHandle, Task,
    WeakEntity, Window, div,
};
use shared_errors::Error;
use shared_types::remote_clone::RemoteCloneRequest;

use crate::atoms::{
    ActionHandler, ButtonKind, TooltipExt, action_click, button, muted_text, press, press_if,
    scroll_column, section_title, tab_reachable,
};
use crate::copy;
use crate::element_ids::{
    FORGE_BACK_ID, FORGE_BODY_ID, FORGE_BROWSE_ID, FORGE_CLONE_SELECTED_ID, FORGE_CLOSE_ID,
    FORGE_DIALOG_SELECTOR, FORGE_NEXT_ID, FORGE_SKIP_ID,
};
use crate::jobs::{BackgroundJobs, tracked_view};
use crate::messages::{MessageCentre, MessageSeverity};
use crate::model::{ForgeAction, ForgeBrowser, WizardStep};
use crate::organisms::{
    ForgeRowMode, ModalSections, ModalShell, forge_repositories, modal_bar, modal_footer,
    modal_shell,
};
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
    focus: FocusHandle,
    take_focus: bool,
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
            focus: cx.focus_handle(),
            take_focus: true,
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
        self.take_focus = true;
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
            ForgeAction::LoadMore => {
                self.take_focus = true;
                self.query(true, cx)
            }
            ForgeAction::Retry => {
                self.take_focus = true;
                self.retry(cx)
            }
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

    fn browser_body(&self, on_action: &ActionHandler<ForgeAction>) -> gpui::Div {
        forge_repositories(&self.browser, ForgeRowMode::CloneEach, &self.scroll, on_action)
    }

    fn wizard_body(&self, step: WizardStep, on_action: &ActionHandler<ForgeAction>) -> gpui::Div {
        match step {
            WizardStep::Welcome => div().child(muted_text(copy::WIZARD_WELCOME_BODY)),
            WizardStep::Connect => layout::column(layout::NORMAL)
                .child(muted_text(copy::WIZARD_CONNECT_BODY))
                .child(forge_repositories(
                    &self.browser,
                    ForgeRowMode::Connected,
                    &self.scroll,
                    on_action,
                )),
            WizardStep::Choose => {
                forge_repositories(&self.browser, ForgeRowMode::SelectMany, &self.scroll, on_action)
            }
            WizardStep::Destination => layout::column(layout::NORMAL)
                .child(muted_text(format!(
                    "{} {}",
                    copy::FORGE_FOLDER,
                    copy::home_relative(&self.folder)
                )))
                .child(layout::inline(layout::NORMAL).child(tab_reachable(button(
                    ButtonKind::Secondary,
                    FORGE_BROWSE_ID,
                    copy::CLONE_BROWSE,
                    press(action_click(on_action, ForgeAction::Browse)),
                )))),
        }
    }

    fn browser_footer(&self, on_action: &ActionHandler<ForgeAction>) -> gpui::Div {
        modal_footer().justify_end().child(tab_reachable(button(
            ButtonKind::Secondary,
            FORGE_CLOSE_ID,
            copy::FORGE_CLOSE,
            press(action_click(on_action, ForgeAction::Close)),
        )))
    }

    fn wizard_footer(&self, step: WizardStep, on_action: &ActionHandler<ForgeAction>) -> gpui::Div {
        let selected = self.browser.selected_count();
        let forward = if step.next().is_none() {
            button(
                ButtonKind::Primary,
                FORGE_CLONE_SELECTED_ID,
                copy::wizard_clone_selected(selected),
                press_if(selected > 0, action_click(on_action, ForgeAction::CloneSelected)),
            )
            .when(selected == 0, |forward| forward.hint(copy::WIZARD_NOTHING_SELECTED))
        } else {
            button(
                ButtonKind::Primary,
                FORGE_NEXT_ID,
                copy::FORGE_NEXT,
                press(action_click(on_action, ForgeAction::Next)),
            )
        };
        modal_footer()
            .justify_between()
            .child(tab_reachable(button(
                ButtonKind::Ghost,
                FORGE_SKIP_ID,
                copy::FORGE_SKIP,
                press(action_click(on_action, ForgeAction::Skip)),
            )))
            .child(
                layout::inline(layout::NORMAL)
                    .children(step.previous().map(|_| {
                        tab_reachable(button(
                            ButtonKind::Secondary,
                            FORGE_BACK_ID,
                            copy::FORGE_BACK,
                            press(action_click(on_action, ForgeAction::Back)),
                        ))
                    }))
                    .child(tab_reachable(forward)),
            )
    }

    fn dialog(&self, on_action: &ActionHandler<ForgeAction>) -> AnyElement {
        let (title, body, footer) = match self.wizard {
            Some(step) => (
                copy::wizard_title(step),
                self.wizard_body(step, on_action),
                self.wizard_footer(step, on_action),
            ),
            None => {
                (copy::FORGE_TITLE, self.browser_body(on_action), self.browser_footer(on_action))
            }
        };
        let escape = Rc::clone(on_action);
        modal_shell(
            &ModalShell {
                selector: FORGE_DIALOG_SELECTOR,
                width_px: theme::FORGE_DIALOG_WIDTH_PX,
                height_px: theme::FORGE_DIALOG_HEIGHT_PX,
                focus: &self.focus,
            },
            ModalSections {
                header: modal_bar().child(section_title(title)),
                toolbar: div(),
                body: layout::column(layout::NORMAL)
                    .flex_1()
                    .min_h_0()
                    .child(scroll_column(FORGE_BODY_ID).p_4().child(body)),
                footer,
            },
            move |_, _, cx| escape(ForgeAction::Close, cx),
        )
    }
}

impl Render for ForgeCloneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.take_focus) {
            window.focus(&self.focus, cx);
        }
        let view = cx.entity();
        let on_action: ActionHandler<ForgeAction> =
            Rc::new(move |action, cx| view.update(cx, |view, cx| view.act(action, cx)));
        self.dialog(&on_action)
    }
}

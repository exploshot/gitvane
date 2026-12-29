use std::rc::Rc;
use std::time::Instant;

use gitvane_core::model_providers::ModelProviderLoginStatus;
use gpui::prelude::*;
use gpui::{Context, Empty, EventEmitter, Window};

use crate::atoms::ActionHandler;
use crate::model::{ManagedCommand, SignInAction, SignInPhase, SignInPrompt};
use crate::molecules::DialogFocus;
use crate::organisms::sign_in_dialog;

pub struct SignInWindow {
    prompt: SignInPrompt,
    focus: DialogFocus,
    shown: Option<(SignInPhase, u64, bool)>,
}

impl EventEmitter<ManagedCommand> for SignInWindow {}

impl SignInWindow {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { prompt: SignInPrompt::default(), focus: DialogFocus::new(cx), shown: None }
    }

    pub fn follow(
        &mut self,
        restart: &ManagedCommand,
        status: &ModelProviderLoginStatus,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        self.prompt.follow(restart, status, now);
        let shown = self
            .prompt
            .view(now)
            .map(|view| (view.phase, view.minutes_left, view.device_code.is_some()));
        if shown != self.shown {
            self.shown = shown;
            cx.notify();
        }
    }

    pub fn finish(&mut self, account: &str, failed: bool, cx: &mut Context<Self>) {
        self.prompt.finish(account, failed);
        cx.notify();
    }

    fn act(&mut self, action: SignInAction, cx: &mut Context<Self>) {
        if let Some(command) = self.prompt.act(action) {
            cx.emit(command);
        }
        cx.notify();
    }
}

impl Render for SignInWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = cx.entity();
        let on_action: ActionHandler<SignInAction> =
            Rc::new(move |action, cx| shell.update(cx, |view, cx| view.act(action, cx)));
        let view = self.prompt.view(Instant::now());
        self.focus.follow(view.is_some(), window, cx);
        match view {
            Some(view) => sign_in_dialog(&view, &self.focus.trap, &on_action),
            None => Empty.into_any_element(),
        }
    }
}

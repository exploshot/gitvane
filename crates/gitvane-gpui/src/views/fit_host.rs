use std::future::Future;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use gitvane_core::ai_help::AiHelpAskResponse;
use gitvane_core::fit_suggestions::{
    CheckedSuggestions, PreparedFitRequest, merge_fit_suggestions,
};
use gpui::{AnyElement, App, Context, Entity, FocusHandle, ScrollHandle};
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::{FitTarget, FitVerdict, StoredFitSuggestions};
use tokio::sync::watch;

use crate::copy;
use crate::managed::ManagedBackend;
use crate::messages::{MessageCentre, MessageSeverity, push_failure, push_severity};
use crate::model::{AskPhase, AskRun, AskStep, FitAsk, decide_step};
use crate::organisms::{FitAction, FitHelp, ai_help_consent_dialog};
use crate::views::bind;

pub(crate) trait FitHost: Sized + 'static {
    fn fit_ask(&self) -> Option<&FitAsk>;
    fn fit_ask_mut(&mut self) -> Option<&mut FitAsk>;
    fn fit_backend(&self, cx: &App) -> Option<ManagedBackend>;
    fn fit_change(&self) -> Option<(PathBuf, FitTarget)>;
    fn fit_messages(&self) -> Entity<MessageCentre>;
    fn fit_spawn<T: 'static>(
        &self,
        label: Option<::texts::Text>,
        work: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
    );
    fn fit_close(&mut self);
    fn open_fit_place(&mut self, path: String, line: u32, cx: &mut Context<Self>);

    fn fit_panel(&self, offered: bool) -> FitHelp<'_> {
        let ask = self.fit_ask();
        FitHelp {
            offered,
            asking: ask.is_some_and(|ask| ask.flow.phase() != AskPhase::Idle),
            answered: ask.and_then(|ask| ask.answered.as_ref()),
        }
    }

    fn fit_action(&mut self, action: FitAction, cx: &mut Context<Self>) {
        match action {
            FitAction::Close => self.fit_close(),
            FitAction::Ask => self.ask_fit_suggestions(cx),
            FitAction::Allow => self.allow_fit_suggestions(cx),
            FitAction::NotNow => {
                if let Some(ask) = self.fit_ask_mut() {
                    ask.prepared = None;
                    ask.flow.cancel();
                }
            }
            FitAction::Open { index, second } => {
                let place = self
                    .fit_ask()
                    .and_then(|ask| ask.answered.as_ref()?.found.get(index))
                    .map(|one| {
                        let suggestion = &one.suggestion;
                        let place = if second { &suggestion.to } else { &suggestion.from };
                        (place.path.clone(), place.line)
                    });
                if let Some((path, line)) = place {
                    self.open_fit_place(path, line, cx);
                }
            }
            FitAction::Confirm(index) => self.judge_fit(index, FitVerdict::Confirmed, cx),
            FitAction::Remove(index) => self.judge_fit(index, FitVerdict::Removed, cx),
        }
        cx.notify();
    }

    fn judge_fit(&mut self, index: usize, verdict: FitVerdict, cx: &mut Context<Self>) {
        let judged = self
            .fit_ask_mut()
            .and_then(|ask| ask.answered.as_mut()?.found.get_mut(index))
            .map(|one| one.verdict = verdict);
        if judged.is_some() {
            self.save_fit(cx);
        }
    }

    fn save_fit(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some((path, _))) = (self.fit_backend(cx), self.fit_change()) else {
            return;
        };
        let Some(ask) = self.fit_ask_mut() else {
            return;
        };
        let head_oid = ask.head_oid.clone();
        let Some(mut suggestions) = ask.answered.clone() else {
            return;
        };
        suggestions.saved_at_ms = chrono::Utc::now().timestamp_millis();
        let saving = backend.fit_suggestions_save(path, head_oid, suggestions);
        self.fit_spawn(None, saving, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                push_failure(&view.fit_messages(), copy::FIT_SAVE_FAILED, &error, cx);
            }
        });
    }

    fn load_saved_fit(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some((path, _))) = (self.fit_backend(cx), self.fit_change()) else {
            return;
        };
        let Some(ask) = self.fit_ask() else {
            return;
        };
        let alive = Rc::downgrade(&ask.alive);
        let loading = backend.fit_suggestions_saved(path, ask.head_oid.clone());
        self.fit_spawn(None, loading, cx, move |view, outcome, cx| match outcome {
            Ok(saved) => {
                if let Some(ask) = same_ask(view, &alive)
                    && ask.answered.is_none()
                {
                    ask.answered = saved;
                    cx.notify();
                }
            }
            Err(error) => {
                push_failure(&view.fit_messages(), copy::FIT_SAVE_FAILED, &error, cx);
            }
        });
    }

    fn ask_fit_suggestions(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.fit_backend(cx) else {
            let error = Error::AiHelp { reason: AiHelpRefusal::Off };
            return push_failure(&self.fit_messages(), copy::FIT_ASK_FAILED, &error, cx);
        };
        let Some((path, target)) = self.fit_change() else {
            return;
        };
        let Some(ask) = self.fit_ask_mut().filter(|ask| ask.flow.phase() == AskPhase::Idle) else {
            return;
        };
        let run = ask.flow.start();
        let alive = Rc::downgrade(&ask.alive);
        let collected_from = backend.repository_clone(path.clone());
        let preparing = async move {
            let collected_from = collected_from.await?;
            backend.fit_suggestions_prepare(collected_from, path, target).await
        };
        self.fit_spawn(Some(copy::FIT_ASKING.as_str()), preparing, cx, move |view, outcome, cx| {
            view.fit_suggestions_prepared(&alive, run, outcome, cx)
        });
    }

    fn fit_suggestions_prepared(
        &mut self,
        alive: &Weak<()>,
        run: AskRun,
        outcome: Result<PreparedFitRequest>,
        cx: &mut Context<Self>,
    ) {
        let Some(ask) = same_ask(self, alive) else {
            return;
        };
        let decided = outcome.and_then(|prepared| {
            let details = prepared.details();
            let step = match ask.flow.stale_or_declined(run, details.consent)? {
                Some(stale) => stale,
                None => ask
                    .flow
                    .apply_decision(decide_step(details.consent, details.size_must_be_shown)),
            };
            Ok((step, prepared))
        });
        match decided {
            Ok((AskStep::Send, prepared)) => self.send_fit_suggestions(run, prepared, cx),
            Ok((AskStep::Confirm, prepared)) => ask.prepared = Some(prepared),
            Ok((AskStep::Stale, _)) => {}
            Err(error) => self.fail_fit_suggestions(run, &error, cx),
        }
        cx.notify();
    }

    fn allow_fit_suggestions(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.fit_ask_mut() else {
            return;
        };
        let run = ask.flow.current_run();
        if let Some(prepared) = ask.prepared.take()
            && ask.flow.begin_send(run)
        {
            self.send_fit_suggestions(run, prepared, cx);
        }
    }

    fn send_fit_suggestions(
        &mut self,
        run: AskRun,
        prepared: PreparedFitRequest,
        cx: &mut Context<Self>,
    ) {
        let backend = self.fit_backend(cx);
        let (Some(backend), Some(ask)) = (backend, self.fit_ask_mut()) else {
            return;
        };
        let (sender, receiver) = watch::channel(false);
        ask.cancel = Some(sender);
        let alive = Rc::downgrade(&ask.alive);
        let question = prepared.consent_question();
        let prepared = prepared.size_shown();
        let sending = async move {
            if let Some(question) = question {
                backend.set_ai_help_consent(question, true).await?;
            }
            backend.fit_suggestions_send(prepared, receiver).await
        };
        self.fit_spawn(Some(copy::FIT_ASKING.as_str()), sending, cx, move |view, outcome, cx| {
            view.finish_fit_suggestions(&alive, run, outcome, cx)
        });
    }

    fn finish_fit_suggestions(
        &mut self,
        alive: &Weak<()>,
        run: AskRun,
        outcome: Result<(CheckedSuggestions, AiHelpAskResponse)>,
        cx: &mut Context<Self>,
    ) {
        let Some(ask) = same_ask(self, alive).filter(|ask| ask.flow.at(run, AskPhase::Running))
        else {
            return;
        };
        match outcome {
            Ok((checked, response)) => {
                let previous: Option<StoredFitSuggestions> = ask.answered.take();
                ask.answered = Some(merge_fit_suggestions(previous, checked));
                ask.cancel = None;
                ask.flow.cancel();
                self.save_fit(cx);
                if let Some(detail) = response.paid_use_unsaved {
                    warn_paid_use_unsaved(&self.fit_messages(), detail, cx);
                }
            }
            Err(error) => self.fail_fit_suggestions(run, &error, cx),
        }
        cx.notify();
    }

    fn fail_fit_suggestions(&mut self, run: AskRun, error: &Error, cx: &mut Context<Self>) {
        if let Some(ask) = self.fit_ask_mut()
            && ask.flow.fail(run)
        {
            ask.cancel = None;
            push_failure(&self.fit_messages(), copy::FIT_ASK_FAILED, error, cx);
        }
    }

    fn fit_consent(
        &self,
        focus: &FocusHandle,
        scroll: &ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let prepared = self.fit_ask()?.prepared.as_ref()?;
        Some(ai_help_consent_dialog(
            prepared.details(),
            focus,
            scroll,
            &bind(&cx.entity(), Self::fit_action),
            FitAction::Allow,
            FitAction::NotNow,
        ))
    }
}

fn same_ask<'a, H: FitHost>(host: &'a mut H, alive: &Weak<()>) -> Option<&'a mut FitAsk> {
    host.fit_ask_mut().filter(|ask| Weak::ptr_eq(&Rc::downgrade(&ask.alive), alive))
}

pub(crate) fn warn_paid_use_unsaved(
    messages: &Entity<MessageCentre>,
    detail: String,
    cx: &mut App,
) {
    push_severity(
        messages,
        MessageSeverity::Warning,
        copy::AI_HELP_PAID_USE_UNSAVED,
        Some(detail),
        None,
        cx,
    );
}

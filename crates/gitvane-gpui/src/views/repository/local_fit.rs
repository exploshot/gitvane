use std::collections::HashMap;

use gitvane_core::ai_help::AiHelpAskResponse;
use gitvane_core::fit_suggestions::{CheckedSuggestions, PreparedFitRequest};
use gpui::{AnyElement, App, Context, FocusHandle, ScrollHandle};
use review_analysis::line_naming;
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::{FitTarget, LocalChange};
use tokio::sync::watch;

use super::RepositoryView;
use super::modal_focus::ModalFocus;
use crate::copy;
use crate::messages::push_failure;
use crate::model::{AskFlow, AskPhase, AskRun, AskStep, Constellation, decide_step};
use crate::organisms::{
    CanvasAction, FitHelp, FitSuggested, LocalFitAction, LocalFitBody, LocalFitModal,
    ai_help_consent_dialog, local_fit_modal,
};
use crate::runtime::local_path;
use crate::views::bind;

struct LocalFitFound {
    constellation: Option<Box<Constellation>>,
    base_oid: String,
    head_oid: String,
    texts: HashMap<String, String>,
}

#[derive(Default)]
struct LocalFitAsk {
    flow: AskFlow,
    prepared: Option<PreparedFitRequest>,
    cancel: Option<watch::Sender<bool>>,
    answered: Option<(Vec<FitSuggested>, usize)>,
}

impl Drop for LocalFitAsk {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.send_replace(true);
        }
    }
}

struct LocalFitShown {
    change: LocalChange,
    found: Option<LocalFitFound>,
    ask: LocalFitAsk,
}

pub(super) struct LocalFitState {
    shown: Option<LocalFitShown>,
    pub(super) modal: ModalFocus,
    scroll: ScrollHandle,
    generation: u64,
    consent_focus: FocusHandle,
    consent_scroll: ScrollHandle,
}

impl LocalFitState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            shown: None,
            modal: ModalFocus::new(cx),
            scroll: ScrollHandle::new(),
            generation: 0,
            consent_focus: cx.focus_handle(),
            consent_scroll: ScrollHandle::new(),
        }
    }
}

impl RepositoryView {
    pub(super) fn local_fit_open(&self) -> bool {
        self.local_fit.shown.is_some()
    }

    pub(super) fn open_local_fit(&mut self, change: LocalChange, cx: &mut Context<Self>) {
        if let Err(error) = local_path(&self.path) {
            self.report_operation_error(copy::FIT_FAILED, &error, cx);
            return;
        }
        self.local_fit.generation += 1;
        let generation = self.local_fit.generation;
        self.local_fit.shown =
            Some(LocalFitShown { change, found: None, ask: LocalFitAsk::default() });
        self.local_fit.scroll = ScrollHandle::new();
        self.local_fit.modal.open();
        let reading = self.runtime.local_fit(self.path.clone(), change);
        self.spawn_tracked(copy::FIT_LOADING, reading, cx, move |view, outcome, cx| {
            if view.local_fit.generation != generation {
                return;
            }
            match (outcome, &mut view.local_fit.shown) {
                (Ok(analysis), Some(shown)) => {
                    shown.found = Some(LocalFitFound {
                        constellation: Constellation::build(&analysis.pages).map(Box::new),
                        base_oid: analysis.base_oid,
                        head_oid: analysis.head_oid,
                        texts: analysis.texts,
                    });
                }
                (Ok(_), None) => {}
                (Err(error), _) => {
                    view.local_fit.shown = None;
                    view.report_operation_error(copy::FIT_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    fn local_fit_canvas(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
        let (unit, name) = match action {
            CanvasAction::OpenFile(unit) => (unit, None),
            CanvasAction::OpenUse { unit, name } => (unit, name),
            _ => return,
        };
        let Some(found) = self.local_fit.shown.as_ref().and_then(|shown| shown.found.as_ref())
        else {
            return;
        };
        let Some(node) = found.constellation.as_ref().and_then(|all| all.nodes().get(unit)) else {
            return;
        };
        let used = name.zip(node.lines).and_then(|(name, (first, last))| {
            let numbered = (1u32..).zip(found.texts.get(&node.path)?.lines());
            line_naming(numbered.filter(|(line, _)| (first..=last).contains(line)), &name)
        });
        let line = used.or(node.lines.map(|(first, _)| first));
        let path = node.path.clone();
        self.open_fit_place(path, line, cx);
    }

    fn open_fit_place(&mut self, path: String, line: Option<u32>, cx: &mut Context<Self>) {
        let Some(shown) = self.local_fit.shown.take() else {
            return;
        };
        let Some(mut found) = shown.found else {
            return;
        };
        let line = line.and_then(|line| usize::try_from(line).ok());
        let committed = match shown.change {
            LocalChange::Unfinished => found.base_oid,
            LocalChange::Branch => found.head_oid,
        };
        match found.texts.remove(&path).filter(|_| shown.change == LocalChange::Unfinished) {
            Some(text) => self.open_held_file(copy::FIT_WORKING_FOLDER, path, line, text, cx),
            None => self.open_revision_file_at_line(committed, path, line, cx),
        }
    }

    fn local_fit_action(&mut self, action: LocalFitAction, cx: &mut Context<Self>) {
        match action {
            LocalFitAction::Close => self.local_fit.shown = None,
            LocalFitAction::Ask => self.ask_fit_suggestions(cx),
            LocalFitAction::Allow => self.allow_fit_suggestions(cx),
            LocalFitAction::NotNow => {
                if let Some(shown) = &mut self.local_fit.shown {
                    shown.ask.prepared = None;
                    shown.ask.flow.cancel();
                }
            }
            LocalFitAction::Open { index, second } => self.open_suggested(index, second, cx),
            LocalFitAction::Confirm(index) => {
                if let Some(found) = self
                    .local_fit
                    .shown
                    .as_mut()
                    .and_then(|shown| shown.ask.answered.as_mut())
                    .and_then(|(found, _)| found.get_mut(index))
                {
                    found.confirmed = true;
                }
            }
            LocalFitAction::Remove(index) => {
                if let Some((found, _)) =
                    self.local_fit.shown.as_mut().and_then(|shown| shown.ask.answered.as_mut())
                    && index < found.len()
                {
                    found.remove(index);
                }
            }
        }
        cx.notify();
    }

    fn open_suggested(&mut self, index: usize, second: bool, cx: &mut Context<Self>) {
        let Some(shown) = &self.local_fit.shown else {
            return;
        };
        let Some(one) = shown.ask.answered.as_ref().and_then(|(all, _)| all.get(index)) else {
            return;
        };
        let place = if second { &one.suggestion.to } else { &one.suggestion.from };
        let (path, line) = (place.path.clone(), place.line);
        self.open_fit_place(path, Some(line), cx);
    }

    fn ask_fit_suggestions(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.managed_backend() else {
            let error = Error::AiHelp { reason: AiHelpRefusal::Off };
            return push_failure(&self.messages, copy::FIT_ASK_FAILED, &error, cx);
        };
        let path = self.path.clone();
        let Some(shown) = &mut self.local_fit.shown else {
            return;
        };
        let Some(found) = &shown.found else {
            return;
        };
        if shown.ask.flow.phase() != AskPhase::Idle {
            return;
        }
        let target = FitTarget::Local(shown.change);
        let run = shown.ask.flow.start();
        let generation = self.local_fit.generation;
        let collected_from = backend.repository_clone(path.clone());
        let preparing = async move {
            let collected_from = collected_from.await?;
            backend.fit_suggestions_prepare(collected_from, path, target).await
        };
        self.spawn_tracked(copy::FIT_ASKING, preparing, cx, move |view, outcome, cx| {
            view.fit_suggestions_prepared(generation, run, outcome, cx)
        });
    }

    fn fit_suggestions_prepared(
        &mut self,
        generation: u64,
        run: AskRun,
        outcome: Result<PreparedFitRequest>,
        cx: &mut Context<Self>,
    ) {
        let current = self.local_fit.generation == generation;
        let Some(shown) = self.local_fit.shown.as_mut().filter(|_| current) else {
            return;
        };
        let decided = outcome.and_then(|prepared| {
            let details = prepared.details();
            let step = match shown.ask.flow.stale_or_declined(run, details.consent)? {
                Some(stale) => stale,
                None => shown
                    .ask
                    .flow
                    .apply_decision(decide_step(details.consent, details.size_must_be_shown)),
            };
            Ok((step, prepared))
        });
        match decided {
            Ok((AskStep::Send, prepared)) => self.send_fit_suggestions(run, prepared, cx),
            Ok((AskStep::Confirm, prepared)) => shown.ask.prepared = Some(prepared),
            Ok((AskStep::Stale, _)) => {}
            Err(error) => self.fail_fit_suggestions(run, &error, cx),
        }
        cx.notify();
    }

    fn allow_fit_suggestions(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.local_fit.shown else {
            return;
        };
        let run = shown.ask.flow.current_run();
        if let Some(prepared) = shown.ask.prepared.take()
            && shown.ask.flow.begin_send(run)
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
        let Some(backend) = self.managed_backend() else {
            return;
        };
        let generation = self.local_fit.generation;
        let Some(shown) = &mut self.local_fit.shown else {
            return;
        };
        let (sender, receiver) = watch::channel(false);
        shown.ask.cancel = Some(sender);
        let question = prepared.consent_question();
        let prepared = prepared.size_shown();
        let sending = async move {
            if let Some(question) = question {
                backend.set_ai_help_consent(question, true).await?;
            }
            backend.fit_suggestions_send(prepared, receiver).await
        };
        self.spawn_tracked(copy::FIT_ASKING, sending, cx, move |view, outcome, cx| {
            view.finish_fit_suggestions(generation, run, outcome, cx)
        });
    }

    fn finish_fit_suggestions(
        &mut self,
        generation: u64,
        run: AskRun,
        outcome: Result<(CheckedSuggestions, AiHelpAskResponse)>,
        cx: &mut Context<Self>,
    ) {
        let current = self.local_fit.generation == generation;
        let Some(shown) = self.local_fit.shown.as_mut().filter(|_| current) else {
            return;
        };
        if !shown.ask.flow.at(run, AskPhase::Running) {
            return;
        }
        match outcome {
            Ok((checked, response)) => {
                let found = checked
                    .kept
                    .into_iter()
                    .map(|suggestion| FitSuggested { suggestion, confirmed: false })
                    .collect();
                shown.ask.answered = Some((found, checked.dropped));
                shown.ask.cancel = None;
                shown.ask.flow.cancel();
                if let Some(detail) = response.paid_use_unsaved {
                    self.warn_paid_use_unsaved(detail, cx);
                }
            }
            Err(error) => self.fail_fit_suggestions(run, &error, cx),
        }
        cx.notify();
    }

    fn fail_fit_suggestions(&mut self, run: AskRun, error: &Error, cx: &mut Context<Self>) {
        if let Some(shown) = &mut self.local_fit.shown
            && shown.ask.flow.fail(run)
        {
            shown.ask.cancel = None;
            push_failure(&self.messages, copy::FIT_ASK_FAILED, error, cx);
        }
    }

    pub(super) fn local_fit_consent_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let prepared = self.local_fit.shown.as_ref()?.ask.prepared.as_ref()?;
        Some(ai_help_consent_dialog(
            prepared.details(),
            &self.local_fit.consent_focus,
            &self.local_fit.consent_scroll,
            &bind(&cx.entity(), Self::local_fit_action),
            LocalFitAction::Allow,
            LocalFitAction::NotNow,
        ))
    }
    pub(super) fn local_fit_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.local_fit.shown.as_ref()?;
        let title = match shown.change {
            LocalChange::Unfinished => copy::PALETTE_ACTION_FIT_UNFINISHED,
            LocalChange::Branch => copy::PALETTE_ACTION_FIT_BRANCH,
        };
        let body = match &shown.found {
            None => LocalFitBody::Loading,
            Some(LocalFitFound { constellation: Some(all), .. }) => LocalFitBody::Ready(all),
            Some(_) => LocalFitBody::Empty,
        };
        let help = FitHelp {
            offered: self.ai_help_off == Some(false),
            asking: shown.ask.flow.phase() != AskPhase::Idle,
            answered: shown.ask.answered.as_ref().map(|(found, dropped)| (&found[..], *dropped)),
        };
        let entity = cx.entity();
        Some(local_fit_modal(
            LocalFitModal {
                title,
                body,
                help,
                scroll: &self.local_fit.scroll,
                focus: &self.local_fit.modal.focus,
            },
            &bind(&entity, Self::local_fit_canvas),
            &bind(&entity, Self::local_fit_action),
        ))
    }
}

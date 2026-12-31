use crate::element_ids;
use gpui::{Context, EventEmitter};
use shared_types::AgentRunId;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::messages::{MessageKey, MessageKind, MessageSeverity, ToastAction};
use crate::model::ModelSignIn;

pub struct ModelSignInRequested(pub Option<ModelSignIn>);

impl EventEmitter<ModelSignInRequested> for AgentsView {}

pub struct RunStoppedAtLimit;

impl EventEmitter<RunStoppedAtLimit> for AgentsView {}

pub(super) enum Attention {
    Plain,
    SignIn(Option<AgentRunId>),
}

impl AgentsView {
    pub(super) fn sign_in_action(
        label: &'static str,
        request: Option<ModelSignIn>,
        cx: &mut Context<Self>,
    ) -> ToastAction {
        let view = cx.weak_entity();
        ToastAction::new(label, move |_, cx| {
            let requested = ModelSignInRequested(request.clone());
            if let Err(error) = view.update(cx, |_, cx| cx.emit(requested)) {
                tracing::warn!(%error, "the agents view is gone");
            }
        })
    }

    pub(super) fn publish_attention_message(
        &mut self,
        notice: (String, Option<String>),
        attention: Attention,
        cx: &mut Context<Self>,
    ) {
        match attention {
            Attention::Plain => {
                let (text, detail) = notice;
                let key = attention_key(&text);
                self.messages.update(cx, |messages, cx| {
                    messages.push_keyed_severity(key, MessageSeverity::Warning, text, detail, cx)
                });
            }
            Attention::SignIn(None) => self.offer_sign_in(notice, None, cx),
            Attention::SignIn(Some(run_id)) => {
                let work = self.runs_backend.refused_sign_in(run_id);
                let job = RunsJob::new(
                    None,
                    copy::AGENT_MODEL_POOL_FAILED.as_str(),
                    copy::AGENT_MODEL_POOL_GROUP.as_str(),
                )
                .failing(|view| view.published_attention = None);
                self.runs_job(
                    job,
                    work,
                    move |view, request, cx| {
                        if view.published_attention.as_ref() == Some(&notice) {
                            view.offer_sign_in(notice, request, cx);
                        }
                    },
                    cx,
                );
            }
        }
    }

    fn offer_sign_in(
        &mut self,
        (text, detail): (String, Option<String>),
        request: Option<ModelSignIn>,
        cx: &mut Context<Self>,
    ) {
        let key = attention_key(&text);
        let action = Self::sign_in_action(copy::MODEL_ACTION_SIGN_IN.as_str(), request, cx);
        self.messages.update(cx, |messages, cx| {
            messages.push_keyed_with_action(key, text, detail, action, cx)
        });
    }

    pub(super) fn request_added_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(request) = self.runs.full_sign_in() {
            cx.emit(ModelSignInRequested(Some(request.clone())));
        }
    }

    pub(super) fn follow_waiting_runs(&mut self, cx: &mut Context<Self>) {
        let stopped = self.runs.waits_at_limit();
        if stopped && !self.limit_offered {
            cx.emit(RunStoppedAtLimit);
        }
        self.limit_offered = stopped;
        let queued = self.runs.queued_in_machine();
        if queued.is_empty() {
            self.show_full_sign_in(None, cx);
            return;
        }
        let work = self.runs_backend.full_sign_in(queued);
        self.runs_job(
            RunsJob::new(
                None,
                copy::AGENT_MODEL_POOL_FAILED.as_str(),
                copy::AGENT_MODEL_POOL_GROUP.as_str(),
            ),
            work,
            |view, full, cx| view.show_full_sign_in(full, cx),
            cx,
        );
    }

    fn show_full_sign_in(&mut self, full: Option<(ModelSignIn, String)>, cx: &mut Context<Self>) {
        let request = full.as_ref().map(|(request, _)| request.clone());
        if !self.runs.apply_full_sign_in(request) {
            return;
        }
        let notice = full.map(|(request, label)| {
            let text = copy::sign_ins_in_use(&label);
            let key = MessageKey {
                group: element_ids::MODEL_SIGN_INS_FULL_GROUP.to_owned(),
                kind: MessageKind::AgentRunFailed,
                code: Some(request.account.clone()),
            };
            let label = copy::MODEL_ACTION_ADD_SIGN_IN;
            (key, text, Self::sign_in_action(label.as_str(), Some(request), cx))
        });
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group(element_ids::MODEL_SIGN_INS_FULL_GROUP, cx);
            if let Some((key, text, action)) = notice {
                messages.push_keyed_with_action(key, text, None, action, cx);
            }
        });
        cx.notify();
    }
}

fn attention_key(text: &str) -> MessageKey {
    MessageKey {
        group: element_ids::AGENT_RUN_ATTENTION_GROUP.to_owned(),
        kind: MessageKind::AgentRunFailed,
        code: Some(text.to_owned()),
    }
}

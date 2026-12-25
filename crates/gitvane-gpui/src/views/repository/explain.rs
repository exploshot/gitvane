use std::future::Future;

use gitvane_core::ai_help::AiHelpAskResponse;
use gitvane_core::explain::{
    ExplainBasis, ExplainMaterialRequest, explain_basis, gather_explain_material,
};
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::explain::{EXPLAIN_DEFAULT_LANGUAGE, ExplainAnswer, ExplainSpan};
use tokio::sync::watch;

use super::*;
use crate::managed::ManagedBackend;
use crate::model::ExplainRun;

#[derive(Debug, Clone, Copy)]
enum ExplainConsentAction {
    Allow,
    NotNow,
}

#[derive(Debug, Clone)]
pub(super) struct ExplainCacheKey {
    repository_id: String,
    service: String,
    scope_key: String,
}

struct FinishExplainArgs {
    run: ExplainRun,
    cache_key: ExplainCacheKey,
    target: ExplainTarget,
    sent: Result<(ExplainAnswer, AiHelpAskResponse)>,
    backend: ManagedBackend,
}

impl RepositoryView {
    pub(super) fn explain_commit(&mut self, sha: &str, cx: &mut Context<Self>) {
        let target = self.explain_commit_target(sha);
        self.start_explain(target, false, cx);
    }

    fn explain_commit_target(&self, sha: &str) -> ExplainTarget {
        if self.graph_members.len() > 1
            && self.graph_members.contains(sha)
            && let Some((old, new)) = self.compare_order()
        {
            return ExplainTarget::Range { old, new };
        }
        ExplainTarget::Commit(sha.to_owned())
    }

    pub(super) fn explain_file_history_entry(
        &mut self,
        sha: String,
        path: String,
        cx: &mut Context<Self>,
    ) {
        self.start_explain(ExplainTarget::File { sha, path }, false, cx);
    }

    fn explain_basis_now(
        &self,
        target: ExplainTarget,
    ) -> impl Future<Output = Result<ExplainBasis>> + use<> {
        let runtime = self.runtime.clone();
        let path = self.shown_path();
        async move {
            let request = ExplainMaterialRequest {
                revision: target.revision(),
                path: target.path().map(str::to_owned),
                include_oldest: target.include_oldest(),
            };
            explain_basis(path, request, move |path, operation| {
                runtime.read_operation(path, operation, Ok)
            })
            .await
        }
    }

    fn start_explain(&mut self, target: ExplainTarget, force: bool, cx: &mut Context<Self>) {
        if self.explain.busy() {
            return;
        }
        let Some(backend) = self.managed_backend() else {
            push_failure(
                &self.messages,
                copy::EXPLAIN_FAILED,
                &Error::AiHelp { reason: AiHelpRefusal::Off },
                cx,
            );
            return;
        };
        let run = self.explain.start(target.clone());
        let runtime = self.runtime.clone();
        let path = self.shown_path();
        let (sender, receiver) = watch::channel(false);
        self.explain_cancel = Some(sender);

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let request = ExplainMaterialRequest {
                revision: target.revision(),
                path: target.path().map(str::to_owned),
                include_oldest: target.include_oldest(),
            };
            let gathered = async {
                let material = gather_explain_material(path, request, move |path, operation| {
                    runtime.read_operation(path, operation, Ok)
                })
                .await?;
                let basis = material.basis.clone();
                let prepared = backend.explain_prepare(material).await?;
                let cache_key = ExplainCacheKey {
                    repository_id: basis.repository_identity.clone(),
                    service: prepared.details().service.address.clone(),
                    scope_key: basis.scope_key(),
                };
                Ok::<_, Error>((basis, cache_key, prepared))
            }
            .await;
            let Some(view) = this.upgrade() else {
                return;
            };
            let (basis, cache_key, prepared) = match gathered {
                Ok(ready) => ready,
                Err(error) => {
                    view.update(cx, |view, cx| view.fail_explain(run, &error, cx));
                    return;
                }
            };
            if !force {
                let cached = match backend
                    .explain_cached(
                        cache_key.repository_id.clone(),
                        cache_key.service.clone(),
                        cache_key.scope_key.clone(),
                        prepared.details().model.clone(),
                        EXPLAIN_DEFAULT_LANGUAGE.to_owned(),
                    )
                    .await
                {
                    Ok(cached) => cached,
                    Err(error) => {
                        view.update(cx, |view, cx| view.fail_explain(run, &error, cx));
                        return;
                    }
                };
                if let Some(answer) = cached {
                    view.update(cx, |view, cx| {
                        if view.explain.show_cached(run, answer) == ExplainOutcome::Answered {
                            view.explain_cancel = None;
                        }
                        cx.notify();
                    });
                    return;
                }
            }
            let (consent, size_must_be_shown) =
                (prepared.details().consent, prepared.details().size_must_be_shown);
            let step = view.update(cx, |view, cx| {
                let step = view.explain.decide(run, basis, consent, size_must_be_shown);
                cx.notify();
                step
            });
            match step {
                Ok(ExplainStep::Send) => {}
                Ok(ExplainStep::Confirm) => {
                    view.update(cx, |view, _| {
                        view.explain_prepared = Some((cache_key, prepared));
                    });
                    return;
                }
                Ok(ExplainStep::Stale) => return,
                Err(error) => {
                    view.update(cx, |view, cx| view.fail_explain(run, &error, cx));
                    return;
                }
            }
            let sent = backend.explain_send(prepared, receiver).await;
            Self::finish_explain(
                &this,
                FinishExplainArgs { run, cache_key, target, sent, backend },
                cx,
            )
            .await;
        })
        .detach();
        cx.notify();
    }

    fn fail_explain(&mut self, run: ExplainRun, error: &Error, cx: &mut Context<Self>) {
        if self.explain.fail(run, error.to_string()) {
            self.explain_cancel = None;
        }
        cx.notify();
    }

    fn explain_consent_action(&mut self, action: ExplainConsentAction, cx: &mut Context<Self>) {
        match action {
            ExplainConsentAction::Allow => self.confirm_explain(cx),
            ExplainConsentAction::NotNow => self.cancel_explain(cx),
        }
    }

    fn confirm_explain(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.managed_backend() else {
            return;
        };
        let Some((cache_key, prepared)) = self.explain_prepared.take() else {
            return;
        };
        let Some(target) = self.explain.target().cloned() else {
            return;
        };
        let run = self.explain.current_run();
        if !self.explain.begin_send(run) {
            return;
        }
        cx.notify();
        let now = self.explain_basis_now(target.clone());
        let (sender, receiver) = watch::channel(false);
        self.explain_cancel = Some(sender);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let now = now.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            let proceed = view.update(cx, |view, cx| {
                let step = view.explain.confirm_unmoved(run, now);
                if let Err(error) = &step {
                    view.fail_explain(run, error, cx);
                }
                cx.notify();
                matches!(step, Ok(ExplainStep::Send))
            });
            if !proceed {
                return;
            }
            let sent = async {
                if let Some(question) = prepared.consent_question() {
                    backend.set_ai_help_consent(question, true).await?;
                }
                backend.explain_send(prepared.size_shown(), receiver).await
            }
            .await;
            Self::finish_explain(
                &this,
                FinishExplainArgs { run, cache_key, target, sent, backend },
                cx,
            )
            .await;
        })
        .detach();
    }

    pub(super) fn cancel_explain(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.explain_cancel.take() {
            cancel.send_replace(true);
        }
        self.explain_prepared = None;
        self.explain.cancel();
        cx.notify();
    }

    async fn finish_explain(this: &WeakEntity<Self>, args: FinishExplainArgs, cx: &mut AsyncApp) {
        let FinishExplainArgs { run, cache_key, target, sent, backend } = args;
        let Some(view) = this.upgrade() else {
            return;
        };
        let answer = match sent {
            Ok((answer, _response)) => answer,
            Err(error) => {
                view.update(cx, |view, cx| view.fail_explain(run, &error, cx));
                return;
            }
        };
        let stored = match backend
            .explain_store(cache_key.repository_id, cache_key.service, cache_key.scope_key, answer)
            .await
        {
            Ok(stored) => stored,
            Err(error) => {
                view.update(cx, |view, cx| view.fail_explain(run, &error, cx));
                return;
            }
        };
        let now = view.update(cx, |view, _| view.explain_basis_now(target)).await;
        view.update(cx, |view, cx| {
            match view.explain.complete(run, now, stored) {
                Ok(ExplainOutcome::Answered) => view.explain_cancel = None,
                Ok(ExplainOutcome::Stale) => {}
                Err(error) => view.fail_explain(run, &error, cx),
            }
            cx.notify();
        });
    }

    fn explain_modal_action(&mut self, action: ExplainModalAction, cx: &mut Context<Self>) {
        match action {
            ExplainModalAction::Copy => self.copy_explain_answer(cx),
            ExplainModalAction::AskAgain => self.ask_explain_again(cx),
            ExplainModalAction::Close => self.cancel_explain(cx),
        }
    }

    fn copy_explain_answer(&mut self, cx: &mut Context<Self>) {
        let Some(answer) = self.explain.answer() else {
            return;
        };
        let text: String = answer.spans.iter().map(ExplainSpan::text).collect();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.announce(copy::EXPLAIN_COPIED, cx);
    }

    fn ask_explain_again(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.explain.target().cloned() else {
            return;
        };
        self.start_explain(target, true, cx);
    }

    pub(super) fn explain_consent_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, prepared) = self.explain_prepared.as_ref()?;
        let on_action = Self::bind(&cx.entity(), Self::explain_consent_action);
        Some(ai_help_consent_dialog(
            prepared.details(),
            &self.explain_focus,
            &self.explain_file_scroll,
            &on_action,
            ExplainConsentAction::Allow,
            ExplainConsentAction::NotNow,
        ))
    }

    pub(super) fn explain_result_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let on_action = Self::bind(&cx.entity(), Self::explain_modal_action);
        let entity = cx.entity();
        let on_navigate: ExplainNavigate = std::rc::Rc::new(move |sha: &str, _window, cx| {
            let sha = sha.to_owned();
            entity.update(cx, |view, cx| view.detail_intent(DetailIntent::Navigate(sha), cx));
        });
        explain_answer_modal(&self.explain, &self.explain_focus, &on_navigate, &on_action)
    }
}

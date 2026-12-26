use std::future::Future;

use gitvane_core::explain::{
    ExplainBasis, ExplainMaterialRequest, PreparedExplainRequest, explain_basis,
    gather_explain_material,
};
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::explain::{ExplainSpan, StoredExplainAnswer};
use tokio::sync::watch;

use super::*;
use crate::jobs::{JobCanceller, track_cancellable};
use crate::managed::ManagedBackend;
use crate::model::AskRun;

#[derive(Debug, Clone, Copy)]
enum ExplainConsentAction {
    Allow,
    NotNow,
}

struct GatheredExplain {
    basis: ExplainBasis,
    prepared: PreparedExplainRequest,
    saved: Result<Option<StoredExplainAnswer>>,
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

    fn explain_target_label(&self, target: &ExplainTarget) -> String {
        let commit = self.graph.detail(target.primary_sha());
        copy::explain_target_label(target, commit.map(|(node, _)| node.summary.as_str()))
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
        let label = copy::job_explaining(&self.explain_target_label(&target));
        let runtime = self.runtime.clone();
        let path = self.shown_path();
        let collected_from = backend.repository_clone(path.clone());
        let (sender, receiver) = watch::channel(false);
        self.explain_cancel = Some(sender);
        let canceller = Self::explain_canceller(run, cx);
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let request = ExplainMaterialRequest {
                revision: target.revision(),
                path: target.path().map(str::to_owned),
                include_oldest: target.include_oldest(),
            };
            let gathering = async {
                let collected_from = collected_from.await?;
                let material = gather_explain_material(path, request, move |path, operation| {
                    runtime.read_operation(path, operation, Ok)
                })
                .await?;
                let basis = material.basis.clone();
                let prepared = backend.explain_prepare(collected_from, material).await?;
                let saved = match prepared.saved_answer_key() {
                    Some(key) if !force => backend.explain_saved(key).await,
                    _ => Ok(None),
                };
                Ok::<_, Error>(GatheredExplain { basis, prepared, saved })
            };
            let gathered =
                track_cancellable(&jobs, &messages, label.clone(), canceller, gathering, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            let released =
                view.update(cx, |view, cx| view.apply_gathered_explain(run, gathered, cx));
            if let Some(prepared) = released {
                Self::send_explain(&this, run, label, backend, prepared, receiver, cx).await;
            }
        })
        .detach();
        cx.notify();
    }

    fn explain_canceller(run: AskRun, cx: &Context<Self>) -> JobCanceller {
        let view = cx.weak_entity();
        Rc::new(move |_, cx| {
            let Some(view) = view.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                if view.explain.busy() && view.explain.current_run() == run {
                    view.cancel_explain(cx);
                }
            });
        })
    }

    fn apply_gathered_explain(
        &mut self,
        run: AskRun,
        gathered: Result<GatheredExplain>,
        cx: &mut Context<Self>,
    ) -> Option<PreparedExplainRequest> {
        cx.notify();
        let decided = gathered.and_then(|GatheredExplain { basis, prepared, saved }| {
            match saved {
                Ok(Some(answer)) => {
                    self.show_saved_explain(run, &prepared, answer, cx);
                    return Ok(None);
                }
                Ok(None) => {}
                Err(error) => {
                    push_failure(&self.messages, copy::EXPLAIN_SAVED_UNREADABLE, &error, cx);
                }
            }
            let (consent, size_must_be_shown) =
                (prepared.details().consent, prepared.details().size_must_be_shown);
            match self.explain.decide(run, basis, consent, size_must_be_shown)? {
                AskStep::Send => return Ok(Some(prepared)),
                AskStep::Confirm => self.explain_prepared = Some(prepared),
                AskStep::Stale => {}
            }
            Ok(None)
        });
        match decided {
            Ok(released) => released,
            Err(error) => {
                self.fail_explain(run, &error, cx);
                None
            }
        }
    }

    fn show_saved_explain(
        &mut self,
        run: AskRun,
        prepared: &PreparedExplainRequest,
        answer: StoredExplainAnswer,
        cx: &mut Context<Self>,
    ) {
        if self.explain.show_cached(run, answer) == ExplainOutcome::Stale {
            return;
        }
        self.explain_cancel = None;
        let (Some(backend), Some(key)) = (self.managed_backend(), prepared.saved_answer_key())
        else {
            return;
        };
        let used = backend.explain_used(key);
        Self::report_explain_storage(used, copy::EXPLAIN_SAVED_UNREADABLE, cx);
    }

    fn report_explain_storage(
        storing: impl Future<Output = Result<()>> + 'static,
        failed: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Err(error) = storing.await
                && let Some(view) = this.upgrade()
            {
                view.update(cx, |view, cx| push_failure(&view.messages, failed, &error, cx));
            }
        })
        .detach();
    }

    fn fail_explain(&mut self, run: AskRun, error: &Error, cx: &mut Context<Self>) {
        if self.explain.fail(run) {
            self.explain_cancel = None;
            push_failure(&self.messages, copy::EXPLAIN_FAILED, error, cx);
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
        let Some(prepared) = self.explain_prepared.take() else {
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
        let label = copy::job_explaining(&self.explain_target_label(&target));
        let now = self.explain_basis_now(target);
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
                matches!(step, Ok(AskStep::Send))
            });
            if !proceed {
                return;
            }
            Self::send_explain(&this, run, label, backend, prepared.size_shown(), receiver, cx)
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

    async fn send_explain(
        this: &WeakEntity<Self>,
        run: AskRun,
        label: String,
        backend: ManagedBackend,
        prepared: PreparedExplainRequest,
        receiver: watch::Receiver<bool>,
        cx: &mut AsyncApp,
    ) {
        let Some(view) = this.upgrade() else {
            return;
        };
        let (jobs, messages, canceller) = view.update(cx, |view, cx| {
            (view.jobs.clone(), view.messages.clone(), Self::explain_canceller(run, cx))
        });
        let sending = async {
            if let Some(question) = prepared.consent_question() {
                backend.set_ai_help_consent(question, true).await?;
            }
            backend.explain_send(prepared.clone(), receiver).await
        };
        let sent = track_cancellable(&jobs, &messages, label, canceller, sending, cx).await;
        view.update(cx, |view, cx| {
            let (answer, response) = match sent {
                Ok(answered) => answered,
                Err(error) => return view.fail_explain(run, &error, cx),
            };
            if let Some(detail) = response.paid_use_unsaved {
                view.warn_paid_use_unsaved(detail, cx);
            }
            if view.explain.complete(run, answer.clone()) == ExplainOutcome::Answered {
                view.explain_cancel = None;
            }
            let saving = backend.explain_save(prepared, answer);
            Self::report_explain_storage(saving, copy::EXPLAIN_NOT_SAVED, cx);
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
        let prepared = self.explain_prepared.as_ref()?;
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
        let on_navigate: ExplainNavigate = Rc::new(move |sha: &str, _window, cx| {
            let sha = sha.to_owned();
            entity.update(cx, |view, cx| view.detail_intent(DetailIntent::Navigate(sha), cx));
        });
        let label = self.explain_target_label(self.explain.target()?);
        explain_answer_modal(&self.explain, label, &self.explain_focus, &on_navigate, &on_action)
    }
}

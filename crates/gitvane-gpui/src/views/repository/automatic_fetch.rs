use std::path::{Path, PathBuf};

use gpui::{App, AsyncApp, Context, Entity, WeakEntity};
use shared_errors::{AutomaticFetchQuestion, AutomaticFetchRefusal, Error};
use shared_types::automatic_fetch::AutomaticFetchChoice;

use super::RepositoryView;
use super::operations::push_note;
use crate::copy;
use crate::jobs::is_superseded;
use crate::messages::{
    MessageCentre, MessageSeverity, ToastAction, automatic_fetch_key, automatic_fetch_pause,
    deliver_from_task,
};
use crate::model::FetchHistory;
use crate::runtime::RepositoryRuntime;

#[derive(Clone)]
pub(super) struct FetchRemote {
    pub(super) runtime: RepositoryRuntime,
    pub(super) messages: Entity<MessageCentre>,
    pub(super) path: PathBuf,
    pub(super) common: PathBuf,
    pub(super) remote: String,
    pub(super) view: WeakEntity<RepositoryView>,
}

impl FetchRemote {
    pub(super) fn failed(self, error: &Error, cx: &mut App) {
        let repository = copy::home_relative(&self.path);
        match error {
            Error::AutomaticFetchAsks { question, .. } => self.ask(question, cx),
            Error::AutomaticFetchRefused { reason: AutomaticFetchRefusal::OnlyByHand, .. } => {}
            Error::AutomaticFetchRefused { .. } => self.messages.update(cx, |messages, cx| {
                let summary = copy::automatic_fetch_refused(&repository, &self.remote);
                let detail = Some(error.to_string());
                messages.push_severity(MessageSeverity::Info, summary, detail, None, cx)
            }),
            _ => {
                let (reason, hand_fetch_helps) = automatic_fetch_pause(error);
                let summary = copy::automatic_fetch_paused(
                    &repository,
                    &self.remote,
                    reason,
                    hand_fetch_helps,
                );
                let retry = hand_fetch_helps.then(|| self.fetch_now());
                let detail = Some(error.to_string());
                self.messages.update(cx, |messages, cx| {
                    let severity = MessageSeverity::Error;
                    messages.push_severity(severity, summary, detail, retry, cx)
                })
            }
        }
    }

    fn fetch_now(&self) -> ToastAction {
        let (view, remote) = (self.view.clone(), self.remote.clone());
        let messages = self.messages.clone();
        ToastAction::new(copy::FETCH_NOW, move |_, cx| {
            let names = vec![remote.clone()];
            if view.update(cx, |view, cx| view.fetch_remotes(names, cx)).is_err() {
                let messages = messages.clone();
                cx.defer(move |cx| push_note(&messages, copy::RETRY_UNAVAILABLE, None, cx));
            }
        })
    }

    fn ask(self, question: &AutomaticFetchQuestion, cx: &mut App) {
        let allowed = AutomaticFetchChoice::Allowed { digest: question.digest.clone() };
        let answers = self
            .answer(copy::FETCH_AUTOMATICALLY, allowed)
            .beside(self.answer(copy::FETCH_ONLY_BY_HAND, AutomaticFetchChoice::ByHand));
        let summary =
            copy::automatic_fetch_question(&copy::home_relative(&self.path), &self.remote);
        let detail = copy::automatic_fetch_question_detail(question);
        let key = automatic_fetch_key(&self.common, &self.remote);
        self.messages.update(cx, |messages, cx| messages.ask(key, summary, detail, answers, cx));
    }

    fn answer(&self, label: &'static str, choice: AutomaticFetchChoice) -> ToastAction {
        let target = self.clone();
        ToastAction::new(label, move |_, cx| target.clone().choose(Some(choice.clone()), cx))
    }

    fn choose(self, choice: Option<AutomaticFetchChoice>, cx: &mut App) {
        let consented = matches!(choice, Some(AutomaticFetchChoice::Allowed { .. }));
        let saving =
            self.runtime.set_automatic_fetch_choice(self.path.clone(), self.remote.clone(), choice);
        let key = automatic_fetch_key(&self.common, &self.remote);
        self.messages.update(cx, |messages, cx| messages.dismiss_key(&key, cx));
        let history = &mut cx.default_global::<FetchHistory>().0;
        let remote = (self.common, self.remote);
        history.remove(&remote);
        if consented {
            history.entry(remote).or_default().consented = true;
        }
        let messages = self.messages;
        cx.spawn(async move |cx: &mut AsyncApp| {
            if let Err(error) = saving.await {
                let detail = Some(error.to_string());
                deliver_from_task(&messages, copy::AUTOMATIC_FETCH_NOT_SAVED, detail, cx);
            }
        })
        .detach();
    }
}

impl RepositoryView {
    pub(super) fn fetch_remote_target(
        &self,
        common: &Path,
        remote: &str,
        cx: &Context<Self>,
    ) -> FetchRemote {
        FetchRemote {
            view: cx.weak_entity(),
            runtime: self.runtime.clone(),
            messages: self.messages.clone(),
            path: self.path.clone(),
            common: common.to_path_buf(),
            remote: remote.to_owned(),
        }
    }

    pub(super) fn toggle_fetch_by_hand(&mut self, remote: &str, cx: &mut Context<Self>) {
        let Some(common) = self.common_directory().map(Path::to_path_buf) else {
            return;
        };
        let by_hand = self.fetch_choices.get(remote) == Some(&AutomaticFetchChoice::ByHand);
        let choice = (!by_hand).then_some(AutomaticFetchChoice::ByHand);
        match &choice {
            Some(choice) => self.fetch_choices.insert(remote.to_owned(), choice.clone()),
            None => self.fetch_choices.remove(remote),
        };
        self.show_fetch_choices();
        self.fetch_remote_target(&common, remote, cx).choose(choice, cx);
        cx.notify();
    }

    pub(super) fn show_fetch_choices(&mut self) {
        let by_hand = self.common_directory().is_some().then(|| {
            self.fetch_choices
                .iter()
                .filter(|(_, choice)| **choice == AutomaticFetchChoice::ByHand)
                .map(|(remote, _)| remote.clone())
                .collect()
        });
        self.management.set_fetch_by_hand(by_hand);
    }

    pub(super) fn refresh_fetch_choices(&mut self, cx: &mut Context<Self>) {
        if self.common_directory().is_none() {
            return;
        }
        let reading = self.runtime.automatic_fetch_choices(self.path.clone());
        self.spawn_restore(reading, cx, |view, outcome, cx| match outcome {
            Ok(choices) => {
                if view.fetch_choices != choices {
                    view.fetch_choices = choices;
                    view.show_fetch_choices();
                    cx.notify();
                }
            }
            Err(error) if is_superseded(&error) => {}
            Err(error) => view.messages.update(cx, |messages, cx| {
                messages.push_error(copy::AUTOMATIC_FETCH_NOT_READ, &error, cx)
            }),
        });
    }
}

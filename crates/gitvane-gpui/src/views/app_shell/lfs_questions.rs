use std::rc::Rc;

use gpui::Context;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::copy;
use crate::organisms::{CheckoutQuestion, LfsConsent};

use super::AppShell;

impl AppShell {
    pub fn follow_lfs_questions(
        &mut self,
        mut questions: UnboundedReceiver<CheckoutQuestion>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Some(question) = questions.recv().await {
                let Some(shell) = this.upgrade() else { return };
                shell.update(cx, |shell, cx| shell.ask_about_lfs(question, cx));
            }
        })
        .detach();
    }

    pub fn ask_about_lfs(&mut self, asked: CheckoutQuestion, cx: &mut Context<Self>) {
        let waiting = self.lfs_questions.iter_mut().find(|waiting| {
            waiting.repository == asked.repository
                && waiting.question.permission == asked.question.permission
        });
        match waiting {
            Some(waiting) => {
                let files = &mut waiting.question.files;
                files.retain(|known| asked.question.files.iter().all(|new| new.path != known.path));
                files.extend(asked.question.files);
            }
            None => self.lfs_questions.push(asked),
        }
        self.show_lfs_question(cx);
    }

    fn show_lfs_question(&mut self, cx: &mut Context<Self>) {
        if self.lfs_consent.is_some() || self.lfs_questions.is_empty() {
            return;
        }
        let asked = self.lfs_questions.remove(0);
        let shell = cx.weak_entity();
        let on_decide = Rc::new(move |accepted: Option<CheckoutQuestion>, cx: &mut gpui::App| {
            if let Some(shell) = shell.upgrade() {
                shell.update(cx, |shell, cx| shell.decide_lfs_question(accepted, cx));
            }
        });
        self.lfs_consent = Some(LfsConsent::for_checkout(asked, on_decide, cx));
        cx.notify();
    }

    fn decide_lfs_question(&mut self, accepted: Option<CheckoutQuestion>, cx: &mut Context<Self>) {
        self.lfs_consent = None;
        cx.notify();
        if let Some(CheckoutQuestion { repository, question }) = accepted
            && let Some(runtime) = &self.repository_runtime
        {
            let filling = runtime.fill_lfs_pointers(repository, question);
            let messages = self.messages.clone();
            cx.spawn(async move |_, cx| {
                if let Err(error) = filling.await {
                    messages.update(cx, |messages, cx| {
                        messages.push_error(copy::LFS_CHECKOUT_FAILED, &error, cx)
                    });
                }
            })
            .detach();
        }
        self.show_lfs_question(cx);
    }
}

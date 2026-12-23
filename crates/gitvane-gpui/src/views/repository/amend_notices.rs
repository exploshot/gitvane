use gpui::Context;

use super::coupling::COUPLING_MESSAGE_GROUP;
use super::{REPOSITORY_UNAVAILABLE_GROUP, RepositoryView};
use crate::copy;
use crate::messages::{MessageKey, MessageKind, MessageSeverity};
use crate::model::{AmendState, Notice};

const AMEND_NOTICE_GROUP: &str = "composer-amend";
pub(super) const MESSAGE_INSIGHTS_NOTICE_GROUP: &str = "composer-message-insights";

#[derive(Debug, Clone)]
pub(super) enum RemoteRewriteCheck {
    Pending,
    Failed,
    Ready(shared_types::RemoteRewrite),
}

impl RemoteRewriteCheck {
    pub(super) fn line(&self) -> Option<String> {
        match self {
            Self::Pending => Some(copy::REMOTE_CHECK_PENDING.to_owned()),
            Self::Failed => Some(copy::REMOTE_CHECK_UNKNOWN.to_owned()),
            Self::Ready(warning) => {
                let text = warning.warning_text();
                (!text.is_empty()).then_some(text)
            }
        }
    }
}

pub(super) struct NoticedComposer {
    amend: AmendState,
    head: Option<String>,
    pub remote_rewrite: Option<RemoteRewriteCheck>,
}

impl NoticedComposer {
    pub(super) const QUIET: Self =
        Self { amend: AmendState::Off, head: None, remote_rewrite: None };
}

impl RepositoryView {
    pub(super) fn notice_group(&self, group: &str) -> String {
        format!("{group}:{}", self.path.display())
    }

    pub(super) fn dismiss_notices_on_release(&self, cx: &mut Context<Self>) {
        let messages = self.messages.clone();
        let groups = [
            AMEND_NOTICE_GROUP,
            COUPLING_MESSAGE_GROUP,
            MESSAGE_INSIGHTS_NOTICE_GROUP,
            REPOSITORY_UNAVAILABLE_GROUP,
            copy::STACK_REMOTE_NOTICE_GROUP,
        ]
        .map(|group| self.notice_group(group));
        cx.on_release(move |_, cx| {
            messages.update(cx, |messages, cx| {
                for group in &groups {
                    messages.dismiss_group(group, cx);
                }
            })
        })
        .detach();
    }

    pub(super) fn sync_notices(
        &mut self,
        group: &str,
        kind: MessageKind,
        notices: &[Notice],
        cx: &mut Context<Self>,
    ) {
        let group = self.notice_group(group);
        let repository = Some(self.repository_label.clone());
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group(&group, cx);
            for notice in notices {
                let key =
                    MessageKey { group: group.clone(), kind, code: Some(notice.summary.clone()) };
                messages.push_keyed_lines_in(
                    key,
                    notice.severity,
                    repository.clone(),
                    notice.summary.clone(),
                    &notice.detail,
                    cx,
                );
            }
        });
    }

    pub(super) fn refresh_amend_notices(&mut self, cx: &mut Context<Self>) {
        let state = self.composer.amend_state(self.shown().head_sha());
        let head = self.shown().head_sha().map(str::to_owned);
        if state == self.noticed.amend && head == self.noticed.head {
            return;
        }
        self.noticed.amend = state;
        self.noticed.head = head.clone();
        self.noticed.remote_rewrite = None;
        if state == AmendState::Current
            && let Some(head) = head
        {
            self.noticed.remote_rewrite = Some(RemoteRewriteCheck::Pending);
            let reading = self.runtime.preview_destructive(
                self.path.clone(),
                shared_types::DestructiveOperation::rewrite_range(None, head.clone()),
            );
            self.spawn_tracked(
                copy::JOB_PREVIEWING_REMOVAL,
                reading,
                cx,
                move |view, outcome, cx| {
                    if view.noticed.head.as_ref() != Some(&head)
                        || view.noticed.amend != AmendState::Current
                    {
                        return;
                    }
                    view.noticed.remote_rewrite = Some(match outcome {
                        Ok(preview) => match preview.remote_rewrite {
                            Some(warning) => RemoteRewriteCheck::Ready(warning),
                            None => RemoteRewriteCheck::Failed,
                        },
                        Err(_) => RemoteRewriteCheck::Failed,
                    });
                    cx.notify();
                },
            );
        }
        let notices = match state {
            AmendState::Off => Vec::new(),
            AmendState::Current => {
                vec![Notice::line(MessageSeverity::Warning, copy::COMPOSER_AMEND_WARNING)]
            }
            AmendState::Unknown => {
                vec![Notice::line(MessageSeverity::Error, copy::COMPOSER_AMEND_HEAD_UNKNOWN)]
            }
            AmendState::Moved => {
                vec![Notice::line(MessageSeverity::Error, copy::COMPOSER_AMEND_HEAD_CHANGED)]
            }
        };
        self.sync_notices(AMEND_NOTICE_GROUP, MessageKind::AmendNotice, &notices, cx);
    }
}

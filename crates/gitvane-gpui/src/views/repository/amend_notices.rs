use gpui::Context;

use super::coupling::COUPLING_MESSAGE_GROUP;
use super::{REPOSITORY_UNAVAILABLE_GROUP, RepositoryView};
use crate::copy;
use crate::messages::{MessageKey, MessageKind, MessageSeverity};
use crate::model::{AmendState, Notice};
use crate::runtime::is_remote_path;

const AMEND_NOTICE_GROUP: &str = "composer-amend";
const IDENTITY_NOTICE_GROUP: &str = "composer-identity";
pub(super) const MESSAGE_INSIGHTS_NOTICE_GROUP: &str = "composer-message-insights";

pub(super) struct NoticedComposer {
    amend: AmendState,
    identity_missing: bool,
}

impl NoticedComposer {
    pub(super) const QUIET: Self = Self { amend: AmendState::Off, identity_missing: false };
}

impl RepositoryView {
    pub(super) fn notice_group(&self, group: &str) -> String {
        format!("{group}:{}", self.path.display())
    }

    pub(super) fn dismiss_notices_on_release(&self, cx: &mut Context<Self>) {
        let messages = self.messages.clone();
        let groups = [
            AMEND_NOTICE_GROUP,
            IDENTITY_NOTICE_GROUP,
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
        if state == self.noticed.amend {
            return;
        }
        self.noticed.amend = state;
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

    pub(super) fn report_identity(&mut self, cx: &mut Context<Self>) {
        let missing = self.identity.is_none() && !is_remote_path(&self.path);
        if missing == self.noticed.identity_missing {
            return;
        }
        self.noticed.identity_missing = missing;
        let notices = if missing {
            vec![Notice::line(MessageSeverity::Error, copy::COMPOSER_IDENTITY_MISSING)]
        } else {
            Vec::new()
        };
        self.sync_notices(IDENTITY_NOTICE_GROUP, MessageKind::IdentityNotice, &notices, cx);
    }
}

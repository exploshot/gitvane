use gpui::Context;

use super::RepositoryView;
use crate::copy;
use crate::messages::{MessageKey, MessageKind, MessageSeverity};
use crate::model::AmendState;

const AMEND_NOTICE_GROUP: &str = "composer-amend";
const IDENTITY_NOTICE_GROUP: &str = "composer-identity";

impl RepositoryView {
    fn notice_group(&self, group: &str) -> String {
        format!("{group}:{}", self.path.display())
    }

    fn notice_key(&self, group: &str, line: &str) -> MessageKey {
        MessageKey {
            group: self.notice_group(group),
            kind: MessageKind::AmendNotice,
            code: Some(line.to_owned()),
        }
    }

    pub(super) fn refresh_amend_notices(&mut self, cx: &mut Context<Self>) {
        let state = self.composer.amend_state(self.shown().head_sha());
        if state == self.amend_noticed {
            return;
        }
        self.amend_noticed = state;
        let notice = match state {
            AmendState::Off => None,
            AmendState::Current => Some((MessageSeverity::Warning, copy::COMPOSER_AMEND_WARNING)),
            AmendState::Unknown => {
                Some((MessageSeverity::Error, copy::COMPOSER_AMEND_HEAD_UNKNOWN))
            }
            AmendState::Moved => Some((MessageSeverity::Error, copy::COMPOSER_AMEND_HEAD_CHANGED)),
        };
        let group = self.notice_group(AMEND_NOTICE_GROUP);
        let key = notice.map(|(_, line)| self.notice_key(AMEND_NOTICE_GROUP, line));
        let repository = Some(self.repository_label.clone());
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group(&group, cx);
            if let (Some((severity, line)), Some(key)) = (notice, key) {
                messages.push_keyed_in(key, severity, repository, line, None, cx);
            }
        });
    }

    pub(super) fn report_identity(&mut self, cx: &mut Context<Self>) {
        let key = self.notice_key(IDENTITY_NOTICE_GROUP, copy::COMPOSER_IDENTITY_MISSING);
        let missing = self.identity.is_none();
        let repository = Some(self.repository_label.clone());
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group(&key.group, cx);
            if missing {
                messages.push_keyed_in(
                    key,
                    MessageSeverity::Error,
                    repository,
                    copy::COMPOSER_IDENTITY_MISSING,
                    None,
                    cx,
                );
            }
        });
    }
}

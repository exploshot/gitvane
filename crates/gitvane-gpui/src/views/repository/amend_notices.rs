use gpui::Context;

use super::RepositoryView;
use crate::copy;
use crate::messages::{MessageKey, MessageKind, MessageSeverity};
use crate::model::AmendState;

impl RepositoryView {
    fn amend_group(&self) -> String {
        format!("{}:{}", copy::AMEND_NOTICE_GROUP, self.path.display())
    }

    pub(super) fn refresh_amend_notices(&mut self, cx: &mut Context<Self>) {
        let state = self.composer.amend_state(self.shown().head_sha());
        let (severity, line) = match state {
            AmendState::Off => (None, copy::COMPOSER_AMEND_WARNING),
            AmendState::Current => (Some(MessageSeverity::Warning), copy::COMPOSER_AMEND_WARNING),
            AmendState::Unknown => {
                (Some(MessageSeverity::Error), copy::COMPOSER_AMEND_HEAD_UNKNOWN)
            }
            AmendState::Moved => (Some(MessageSeverity::Error), copy::COMPOSER_AMEND_HEAD_CHANGED),
        };
        let group = self.amend_group();
        let repository = Some(self.repository_label.clone());
        self.messages.update(cx, |messages, cx| match severity {
            None => messages.dismiss_group(&group, cx),
            Some(severity) => {
                messages.dismiss_group_except(&group, line, cx);
                let key = MessageKey {
                    group,
                    kind: MessageKind::AmendNotice,
                    code: Some(line.to_owned()),
                };
                messages.push_keyed_in(key, severity, repository, line, None, cx);
            }
        });
    }
}

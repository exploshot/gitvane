use gpui::Context;

use super::RepositoryView;
use crate::copy;
use crate::messages::{MessageKey, MessageKind, MessageSeverity};
use crate::model::AmendState;

const AMEND_NOTICE_GROUP: &str = "composer-amend";
const IDENTITY_NOTICE_GROUP: &str = "composer-identity";

#[derive(Debug, Clone, Copy)]
pub(super) struct NoticedComposer {
    amend: AmendState,
    identity_missing: bool,
}

impl NoticedComposer {
    pub(super) const QUIET: Self = Self { amend: AmendState::Off, identity_missing: false };
}

type Notice = Option<(MessageSeverity, &'static str)>;

impl RepositoryView {
    fn replace_notice(&mut self, group: &str, notice: Notice, cx: &mut Context<Self>) {
        let group = format!("{group}:{}", self.path.display());
        let repository = Some(self.repository_label.clone());
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group(&group, cx);
            if let Some((severity, line)) = notice {
                let key = MessageKey {
                    group,
                    kind: MessageKind::AmendNotice,
                    code: Some(line.to_owned()),
                };
                messages.push_keyed_in(key, severity, repository, line, None, cx);
            }
        });
    }

    pub(super) fn refresh_amend_notices(&mut self, cx: &mut Context<Self>) {
        let state = self.composer.amend_state(self.shown().head_sha());
        if state == self.noticed.amend {
            return;
        }
        self.noticed.amend = state;
        let notice = match state {
            AmendState::Off => None,
            AmendState::Current => Some((MessageSeverity::Warning, copy::COMPOSER_AMEND_WARNING)),
            AmendState::Unknown => {
                Some((MessageSeverity::Error, copy::COMPOSER_AMEND_HEAD_UNKNOWN))
            }
            AmendState::Moved => Some((MessageSeverity::Error, copy::COMPOSER_AMEND_HEAD_CHANGED)),
        };
        self.replace_notice(AMEND_NOTICE_GROUP, notice, cx);
    }

    pub(super) fn report_identity(&mut self, cx: &mut Context<Self>) {
        let missing = self.identity.is_none();
        if missing == self.noticed.identity_missing {
            return;
        }
        self.noticed.identity_missing = missing;
        let notice = missing.then_some((MessageSeverity::Error, copy::COMPOSER_IDENTITY_MISSING));
        self.replace_notice(IDENTITY_NOTICE_GROUP, notice, cx);
    }
}

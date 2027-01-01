use gpui::{App, Entity};
use shared_errors::Result;

use crate::jobs::is_superseded;
use crate::messages::{MessageCentre, MessageKey, MessageKind, failure_detail};
use crate::model::is_browsable;

pub fn open_external(
    url: Result<Option<String>>,
    failure_copy: ::texts::Text,
    messages: &Entity<MessageCentre>,
    group: Option<&str>,
    cx: &mut App,
) {
    let detail = match url {
        Ok(Some(url)) if is_browsable(&url) => {
            cx.open_url(&url);
            return;
        }
        Ok(_) => None,
        Err(error) if is_superseded(&error) => return,
        Err(error) => Some(failure_detail(&error)),
    };
    messages.update(cx, |messages, cx| match group {
        Some(group) => messages.push_keyed(
            MessageKey {
                group: group.to_owned(),
                kind: MessageKind::ExternalOpenFailed,
                code: Some(failure_copy.to_owned()),
            },
            failure_copy,
            detail,
            cx,
        ),
        None => messages.push(failure_copy, detail, cx),
    });
}

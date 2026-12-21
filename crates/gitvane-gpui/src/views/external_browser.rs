use gpui::{App, Entity};
use shared_errors::Result;

use crate::messages::MessageCentre;
use crate::model::is_browsable;

pub(crate) fn open_external(
    url: Result<Option<String>>,
    failure_copy: &'static str,
    messages: &Entity<MessageCentre>,
    cx: &mut App,
) {
    match url {
        Ok(Some(url)) if is_browsable(&url) => cx.open_url(&url),
        Ok(_) => messages.update(cx, |messages, cx| messages.push(failure_copy, None, cx)),
        Err(error) => {
            messages.update(cx, |messages, cx| messages.push_error(failure_copy, &error, cx))
        }
    }
}

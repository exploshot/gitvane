use gpui::Context;

use crate::copy;
use crate::messages::{MessageCentre, MessageKey, MessageKind};

const PROFILES_MESSAGE_GROUP: &str = "remote-worker-profiles";

pub fn report_profiles_failure(
    messages: &mut MessageCentre,
    endpoint: &str,
    detail: &str,
    cx: &mut Context<MessageCentre>,
) {
    let key = MessageKey {
        group: PROFILES_MESSAGE_GROUP.to_owned(),
        kind: MessageKind::RemoteWorkerProfilesFailed,
        code: Some(endpoint.to_owned()),
    };
    messages.push_keyed(key, copy::WORKER_PROFILES_FAILED, Some(detail.to_owned()), cx);
}

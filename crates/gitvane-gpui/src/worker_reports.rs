use gpui::Context;

use crate::copy;
use crate::messages::{MessageCentre, MessageKey, MessageKind};

const PROFILES_MESSAGE_GROUP: &str = "remote-worker-profiles";
const ACKNOWLEDGE_MESSAGE_GROUP: &str = "remote-worker-acknowledge";
const BUNDLE_MESSAGE_GROUP: &str = "remote-worker-bundle";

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

pub fn report_acknowledge_failure(
    messages: &mut MessageCentre,
    endpoint: &str,
    detail: &str,
    cx: &mut Context<MessageCentre>,
) {
    let key = MessageKey {
        group: ACKNOWLEDGE_MESSAGE_GROUP.to_owned(),
        kind: MessageKind::RemoteWorkerAcknowledgeFailed,
        code: Some(endpoint.to_owned()),
    };
    messages.push_keyed(key, copy::WORKER_ACKNOWLEDGE_FAILED, Some(detail.to_owned()), cx);
}

pub fn report_bundle_failure(
    messages: &mut MessageCentre,
    endpoint: &str,
    cx: &mut Context<MessageCentre>,
) {
    let key = MessageKey {
        group: BUNDLE_MESSAGE_GROUP.to_owned(),
        kind: MessageKind::RemoteWorkerBundleFailed,
        code: Some(endpoint.to_owned()),
    };
    messages.push_keyed(key, copy::WORKER_BUNDLE_FAILED_VERIFICATION, None, cx);
}

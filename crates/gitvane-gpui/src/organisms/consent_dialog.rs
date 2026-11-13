use gpui::prelude::*;
use gpui::{App, ClipboardItem, Div, SharedString, div, rgb};
use shared_types::remote_consent::RemoteDeploymentConsentRequest;

use crate::atoms::ClickHandler;
use crate::atoms::{action_button, muted_text, section_title, text_action};
use crate::copy;
use crate::element_ids::{
    CONSENT_APPROVE_ID, CONSENT_APPROVE_SELECTOR, CONSENT_ARTIFACT_DIGEST_ID, CONSENT_DECLINE_ID,
    CONSENT_DECLINE_SELECTOR, CONSENT_DIALOG_SELECTOR, CONSENT_RESOURCE_DIGEST_ID,
    consent_detail_selector,
};
use crate::theme;

fn detail(label: &str, value: String) -> Div {
    let selector = consent_detail_selector(label);
    div()
        .debug_selector(move || selector)
        .flex()
        .gap_2()
        .child(muted_text(SharedString::from(format!("{label}:"))))
        .child(div().text_sm().child(SharedString::from(value)))
}

fn request_details(request: &RemoteDeploymentConsentRequest) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(detail(copy::CONSENT_HOST, request.host().to_owned()))
        .children(request.user().map(|user| detail(copy::CONSENT_USER, user.to_owned())))
        .child(detail(copy::CONSENT_PORT, request.port().to_string()))
        .children(
            request
                .proxy_command()
                .map(|command| detail(copy::CONSENT_PROXY_COMMAND, command.to_owned())),
        )
        .children(
            request.proxy_jump().map(|jump| detail(copy::CONSENT_PROXY_JUMP, jump.to_owned())),
        )
        .children(request.artifacts().iter().enumerate().flat_map(|(index, artifact)| {
            [
                detail(
                    copy::CONSENT_ARTIFACT,
                    format!("{} {}", artifact.target.as_str(), artifact.binary_version),
                ),
                detail(copy::CONSENT_PROTOCOL, artifact.protocol_version.to_string()),
                digest_detail((CONSENT_ARTIFACT_DIGEST_ID, index), &artifact.sha256),
                detail(copy::CONSENT_SIZE, copy::consent_bytes(artifact.byte_length)),
            ]
        }))
        .child(detail(copy::CONSENT_RESOURCES, request.resources().len().to_string()))
        .children(request.resources().iter().enumerate().flat_map(|(index, resource)| {
            [
                detail(copy::CONSENT_RESOURCE_PREFIX, resource.path.clone()),
                digest_detail((CONSENT_RESOURCE_DIGEST_ID, index), &resource.sha256),
                detail(copy::CONSENT_SIZE, copy::consent_bytes(resource.byte_length)),
            ]
        }))
        .child(detail(copy::CONSENT_STAGING, request.remote_staging_path().to_owned()))
        .child(detail(
            copy::CONSENT_CLEANUP,
            copy::consent_cleanup(
                request.staging_removed_after_launch(),
                request.staging_may_remain_after_interrupted_upload(),
            )
            .to_owned(),
        ))
}

fn digest_detail(id: (&'static str, usize), sha256: &str) -> Div {
    let digest = sha256.to_owned();
    detail(copy::CONSENT_DIGEST, sha256.to_owned()).child(text_action(
        id,
        copy::CONSENT_COPY_DIGEST,
        true,
        move |_, _, cx: &mut App| cx.write_to_clipboard(ClipboardItem::new_string(digest.clone())),
    ))
}

pub fn consent_dialog(
    request: Option<&RemoteDeploymentConsentRequest>,
    deciding: bool,
    on_approve: ClickHandler,
    on_decline: ClickHandler,
) -> Div {
    let body = match request {
        Some(request) => request_details(request),
        None => div().child(muted_text(copy::CONSENT_PREPARING)),
    };
    let approvable = request.is_some() && !deciding;
    let declinable = !deciding;
    div()
        .debug_selector(|| CONSENT_DIALOG_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().warning))
        .bg(rgb(theme::palette().surface_raised))
        .child(section_title(copy::CONSENT_TITLE))
        .child(body)
        .child(
            div()
                .flex()
                .gap_2()
                .child(div().debug_selector(|| CONSENT_APPROVE_SELECTOR.to_owned()).child(
                    action_button(
                        CONSENT_APPROVE_ID,
                        copy::CONSENT_APPROVE,
                        approvable,
                        move |event, window, cx| on_approve(event, window, cx),
                    ),
                ))
                .child(div().debug_selector(|| CONSENT_DECLINE_SELECTOR.to_owned()).child(
                    action_button(
                        CONSENT_DECLINE_ID,
                        copy::CONSENT_DECLINE,
                        declinable,
                        move |event, window, cx| on_decline(event, window, cx),
                    ),
                )),
        )
}

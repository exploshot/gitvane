use gpui::prelude::*;
use gpui::{App, ClipboardItem, Div, SharedString, div, px};
use shared_types::remote_consent::RemoteDeploymentConsentRequest;

use crate::atoms::ClickHandler;
use crate::atoms::{
    ButtonKind, button, dialog_actions, dialog_panel, muted_text, press, press_if, section_title,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    CONSENT_APPROVE_ID, CONSENT_ARTIFACT_DIGEST_ID, CONSENT_DECLINE_ID, CONSENT_DIALOG_SELECTOR,
    CONSENT_RESOURCE_DIGEST_ID, consent_detail_selector,
};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn detail(label: &str, value: String) -> Div {
    let selector = consent_detail_selector(label);
    div()
        .debug_selector(move || selector)
        .flex()
        .gap_2()
        .items_start()
        .child(
            div()
                .flex_none()
                .w(px(theme::CONSENT_LABEL_WIDTH_PX))
                .child(muted_text(SharedString::from(format!("{label}:")))),
        )
        .child(div().flex_1().min_w_0().type_primary().child(SharedString::from(value)))
}

fn request_details(request: &RemoteDeploymentConsentRequest) -> Div {
    v_flex()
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
    let selector = consent_detail_selector(copy::CONSENT_DIGEST);
    div()
        .debug_selector(move || selector)
        .flex()
        .gap_2()
        .items_start()
        .child(
            div()
                .flex_none()
                .w(px(theme::CONSENT_LABEL_WIDTH_PX))
                .child(muted_text(SharedString::from(format!("{}:", copy::CONSENT_DIGEST)))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .type_primary()
                .child(SharedString::from(sha256.to_owned())),
        )
        .child(
            text_action(
                id,
                copy::CONSENT_COPY_DIGEST,
                press(move |_, _, cx: &mut App| {
                    cx.write_to_clipboard(ClipboardItem::new_string(digest.clone()))
                }),
            )
            .flex_none(),
        )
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
    dialog_panel(theme::palette().warning)
        .debug_selector(|| CONSENT_DIALOG_SELECTOR.to_owned())
        .w_full()
        .child(section_title(copy::CONSENT_TITLE))
        .child(body)
        .child(dialog_actions(
            button(
                ButtonKind::Secondary,
                CONSENT_DECLINE_ID,
                copy::CONSENT_DECLINE,
                press_if(declinable, move |event, window, cx| on_decline(event, window, cx)),
            ),
            button(
                ButtonKind::Primary,
                CONSENT_APPROVE_ID,
                copy::CONSENT_APPROVE,
                press_if(approvable, move |event, window, cx| on_approve(event, window, cx)),
            ),
        ))
}

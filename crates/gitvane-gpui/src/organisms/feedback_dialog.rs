use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ScrollHandle, SharedString, div, px, rgb};
use shared_types::{FeedbackAttachment, FeedbackAttachmentKind};

use crate::atoms::{
    ActionHandler, ButtonKind, FocusRing, action_click, button, meta_text, muted_text,
    scrolled_rows, section_title, text_action, toggle, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    FEEDBACK_ANONYMOUS_ID, FEEDBACK_CLOSE_ID, FEEDBACK_DESCRIPTION_ID, FEEDBACK_DIALOG_SELECTOR,
    FEEDBACK_EMAIL_ID, FEEDBACK_IMAGES_ID, FEEDBACK_LOG_LIST_ID, FEEDBACK_LOGS_ID,
    FEEDBACK_RELOAD_ID, FEEDBACK_SEND_ID, FEEDBACK_SUMMARY_ID, feedback_kind_id,
    feedback_remove_id,
};
use crate::model::{FeedbackAction, FeedbackField, FeedbackForm, FeedbackPending};
use crate::molecules::{Segment, field_row_flagged, labeled_input, segmented_control};
use crate::theme;

const BASE64_GROUP_CHARS: usize = 4;
const BASE64_GROUP_BYTES: usize = 3;
const BYTES_PER_KIB: usize = 1024;

pub struct FeedbackDialogProps<'a> {
    pub form: &'a FeedbackForm,
    pub log_scroll: &'a ScrollHandle,
    pub focus: &'a FocusRing,
    pub on_action: &'a ActionHandler<FeedbackAction>,
}

fn field_id(field: FeedbackField) -> &'static str {
    match field {
        FeedbackField::Email => FEEDBACK_EMAIL_ID,
        FeedbackField::Summary => FEEDBACK_SUMMARY_ID,
        FeedbackField::Description => FEEDBACK_DESCRIPTION_ID,
    }
}

fn field_row(form: &FeedbackForm, field: FeedbackField, props: &FeedbackDialogProps) -> Div {
    let focused = form.focused() == Some(field);
    let click = action_click(props.on_action, FeedbackAction::Focus(field));
    if field.multiline() {
        return labeled_input(
            field_id(field),
            field.label(),
            form.text(field),
            field.placeholder(),
            focused,
            theme::FEEDBACK_DESCRIPTION_MIN_HEIGHT_PX,
            click,
        );
    }
    field_row_flagged(
        SharedString::from(field_id(field)),
        field.label(),
        form.text(field),
        field.placeholder(),
        focused,
        field == FeedbackField::Email && form.email_invalid(),
        click,
    )
}

fn anonymous_row(form: &FeedbackForm, props: &FeedbackDialogProps) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(toggle(
            FEEDBACK_ANONYMOUS_ID,
            form.anonymous(),
            !form.locked(),
            action_click(props.on_action, FeedbackAction::ToggleAnonymous),
        ))
        .child(section_title(copy::FEEDBACK_ANONYMOUS))
}

fn kind_row(form: &FeedbackForm, props: &FeedbackDialogProps, cx: &App) -> Div {
    let segments = form
        .kinds()
        .iter()
        .enumerate()
        .map(|(index, kind)| {
            let id = feedback_kind_id(index);
            Segment {
                focus: Some(props.focus.handle(&id, cx)),
                id,
                label: SharedString::from(kind.name.clone()),
                active: form.kind() == Some(index),
                enabled: !form.locked(),
                on_click: Box::new(action_click(
                    props.on_action,
                    FeedbackAction::SelectKind(index),
                )),
            }
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::FEEDBACK_TYPE))
                .child(text_action(
                    FEEDBACK_RELOAD_ID,
                    copy::FEEDBACK_RELOAD,
                    form.pending() == FeedbackPending::Idle,
                    action_click(props.on_action, FeedbackAction::Reload),
                )),
        )
        .child(segmented_control(segments))
}

fn attachment_label(attachment: &FeedbackAttachment) -> String {
    let kind = match attachment.kind {
        FeedbackAttachmentKind::ViewScreenshot => copy::FEEDBACK_ATTACHMENT_SCREENSHOT,
        FeedbackAttachmentKind::UserImage => copy::FEEDBACK_ATTACHMENT_IMAGE,
        FeedbackAttachmentKind::Logs => copy::FEEDBACK_ATTACHMENT_LOGS,
    };
    let size =
        attachment.data_base64.len() / BASE64_GROUP_CHARS * BASE64_GROUP_BYTES / BYTES_PER_KIB;
    format!("{kind}: {} ({size} {})", attachment.file_name, copy::FEEDBACK_FILE_SIZE_UNIT)
}

fn attachment_rows(form: &FeedbackForm, props: &FeedbackDialogProps) -> Vec<AnyElement> {
    form.attachments()
        .iter()
        .enumerate()
        .map(|(index, attachment)| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(muted_text(attachment_label(attachment)))
                .child(text_action(
                    feedback_remove_id(index),
                    copy::FEEDBACK_REMOVE,
                    !form.locked(),
                    action_click(props.on_action, FeedbackAction::Remove(index)),
                ))
                .into_any_element()
        })
        .collect()
}

fn log_preview(form: &FeedbackForm, props: &FeedbackDialogProps) -> Div {
    let lines = form.log_lines();
    let window = scrolled_rows(props.log_scroll, lines.len(), theme::FEEDBACK_LOG_ROW_PX);
    let rows = lines[window.clone()]
        .iter()
        .map(|line| {
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_xs()
                .child(SharedString::from(line.clone()))
                .into_any_element()
        })
        .collect();
    div().flex().flex_col().gap_1().child(meta_text(copy::FEEDBACK_LOG_PREVIEW)).child(
        div()
            .flex()
            .flex_col()
            .h(px(theme::FEEDBACK_LOG_VIEWPORT_PX))
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::palette().control_border))
            .bg(rgb(theme::palette().surface_sunken))
            .child(virtual_list(
                FEEDBACK_LOG_LIST_ID,
                props.log_scroll,
                lines.len(),
                window,
                theme::FEEDBACK_LOG_ROW_PX,
                rows,
            )),
    )
}

fn attachments_section(form: &FeedbackForm, props: &FeedbackDialogProps) -> Div {
    let idle = form.pending() == FeedbackPending::Idle;
    let can_add = idle && form.attachment_slots() > 0;
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(copy::FEEDBACK_ATTACHMENTS))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(text_action(
                    FEEDBACK_IMAGES_ID,
                    copy::FEEDBACK_ADD_IMAGES,
                    can_add,
                    action_click(props.on_action, FeedbackAction::AddImages),
                ))
                .child(meta_text(copy::FEEDBACK_IMAGE_HINT)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(toggle(
                    FEEDBACK_LOGS_ID,
                    form.has_logs(),
                    idle && (form.has_logs() || form.attachment_slots() > 0),
                    action_click(props.on_action, FeedbackAction::ToggleLogs),
                ))
                .child(section_title(copy::FEEDBACK_LOGS)),
        )
        .children(attachment_rows(form, props))
        .children(form.has_logs().then(|| log_preview(form, props)))
}

fn send_label(form: &FeedbackForm) -> &'static str {
    match (form.pending(), form.uncertain()) {
        (FeedbackPending::Sending, _) => copy::FEEDBACK_SENDING,
        (_, true) => copy::FEEDBACK_SEND_AGAIN,
        (_, false) => copy::FEEDBACK_SEND,
    }
}

pub fn feedback_dialog(props: FeedbackDialogProps, cx: &App) -> Div {
    let palette = theme::palette();
    let form = props.form;
    let identity = if form.anonymous() {
        muted_text(copy::FEEDBACK_ANONYMOUS_HINT)
    } else {
        field_row(form, FeedbackField::Email, &props)
    };
    div()
        .debug_selector(|| FEEDBACK_DIALOG_SELECTOR.to_owned())
        .w(px(theme::FEEDBACK_DIALOG_WIDTH_PX))
        .max_h_full()
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface_raised))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::FEEDBACK_TITLE))
                .child(text_action(
                    FEEDBACK_CLOSE_ID,
                    copy::FEEDBACK_CLOSE,
                    !form.locked(),
                    action_click(props.on_action, FeedbackAction::Close),
                )),
        )
        .child(muted_text(copy::FEEDBACK_PRIVACY))
        .child(anonymous_row(form, &props))
        .child(identity)
        .child(field_row(form, FeedbackField::Summary, &props))
        .child(field_row(form, FeedbackField::Description, &props))
        .child(kind_row(form, &props, cx))
        .child(attachments_section(form, &props))
        .child(div().flex().justify_end().child(button(
            ButtonKind::Primary,
            FEEDBACK_SEND_ID,
            send_label(form),
            form.can_send(),
            action_click(props.on_action, FeedbackAction::Submit),
        )))
}

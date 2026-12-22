use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ObjectFit, ScrollHandle, SharedString, div, img, px, rgb};
use shared_types::{FeedbackAttachment, FeedbackAttachmentKind};

use crate::atoms::{
    ActionHandler, ButtonKind, FocusRing, action_click, button, dialog_panel, edit_action, log_row,
    meta_text, muted_text, press_if, scrolled_rows, section_title, text_action, text_input, toggle,
    virtual_list,
};
use crate::copy;
use crate::element_ids::{
    FEEDBACK_ANONYMOUS_ID, FEEDBACK_CLOSE_ID, FEEDBACK_DESCRIPTION_ID, FEEDBACK_DIALOG_SELECTOR,
    FEEDBACK_EMAIL_ID, FEEDBACK_FORGET_EMAIL_ID, FEEDBACK_IMAGES_ID, FEEDBACK_LOG_LIST_ID,
    FEEDBACK_LOGS_ID, FEEDBACK_RELOAD_ID, FEEDBACK_SEND_ID, FEEDBACK_SUMMARY_ID, feedback_kind_id,
    feedback_remove_id,
};
use crate::model::{FeedbackAction, FeedbackField, FeedbackForm, FeedbackPending};
use crate::molecules::{field_row, focus_segment, labeled_input, segmented_control};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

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

fn feedback_field_row(
    form: &FeedbackForm,
    field: FeedbackField,
    props: &FeedbackDialogProps,
) -> Div {
    let input = text_input(
        field_id(field),
        form.text(field),
        field.placeholder(),
        edit_action(props.on_action, move |text| FeedbackAction::Edit(field, text)),
    )
    .on_enter_action(props.on_action, FeedbackAction::Submit)
    .tab_navigates()
    .autofocus(field == FeedbackField::Summary)
    .invalid(field == FeedbackField::Email && form.email_invalid())
    .multiline_when(field.multiline(), theme::FEEDBACK_DESCRIPTION_MIN_HEIGHT_PX);
    if field.multiline() {
        return labeled_input(field.label(), input);
    }
    field_row(SharedString::from(field_id(field)), field.label(), input)
}

fn anonymous_row(form: &FeedbackForm, props: &FeedbackDialogProps) -> Div {
    layout::inline(layout::NORMAL)
        .child(toggle(
            FEEDBACK_ANONYMOUS_ID,
            form.anonymous(),
            press_if(
                !form.locked(),
                action_click(props.on_action, FeedbackAction::ToggleAnonymous),
            ),
        ))
        .child(section_title(copy::FEEDBACK_ANONYMOUS))
}

fn kind_row(form: &FeedbackForm, props: &FeedbackDialogProps, cx: &App) -> Div {
    let segments = form
        .kinds()
        .iter()
        .enumerate()
        .map(|(index, kind)| {
            focus_segment(
                (props.focus, cx),
                feedback_kind_id(index),
                kind.name.clone(),
                form.kind() == Some(index),
                press_if(
                    !form.locked(),
                    action_click(props.on_action, FeedbackAction::SelectKind(index)),
                ),
            )
        })
        .collect();
    layout::column(layout::COMPACT)
        .child(
            gpui_base::h_flex().justify_between().child(section_title(copy::FEEDBACK_TYPE)).child(
                text_action(
                    FEEDBACK_RELOAD_ID,
                    copy::FEEDBACK_RELOAD,
                    press_if(
                        form.pending() == FeedbackPending::Idle,
                        action_click(props.on_action, FeedbackAction::Reload),
                    ),
                ),
            ),
        )
        .child(segmented_control(segments))
}

fn attachment_label(attachment: &FeedbackAttachment, previewed: bool) -> String {
    let kind = match attachment.kind {
        FeedbackAttachmentKind::ViewScreenshot => copy::FEEDBACK_ATTACHMENT_SCREENSHOT,
        FeedbackAttachmentKind::UserImage => copy::FEEDBACK_ATTACHMENT_IMAGE,
        FeedbackAttachmentKind::Logs => copy::FEEDBACK_ATTACHMENT_LOGS,
    };
    let size =
        attachment.data_base64.len() / BASE64_GROUP_CHARS * BASE64_GROUP_BYTES / BYTES_PER_KIB;
    let name = &attachment.file_name;
    let unit = copy::FEEDBACK_FILE_SIZE_UNIT;
    if previewed || attachment.kind == FeedbackAttachmentKind::Logs {
        format!("{kind}: {name} ({size} {unit})")
    } else {
        format!("{kind}: {name} ({size} {unit}, {})", copy::FEEDBACK_NO_PREVIEW)
    }
}

fn attachment_rows(form: &FeedbackForm, props: &FeedbackDialogProps) -> Vec<AnyElement> {
    form.attachments()
        .iter()
        .enumerate()
        .map(|(index, attachment)| {
            let thumbnail = form.thumbnail(index);
            let label = attachment_label(attachment, thumbnail.is_some());
            layout::inline(layout::NORMAL)
                .children(thumbnail.map(|image| {
                    img(image)
                        .flex_none()
                        .size(px(theme::FEEDBACK_THUMBNAIL_PX))
                        .object_fit(ObjectFit::ScaleDown)
                }))
                .child(muted_text(label).flex_1().min_w_0())
                .child(text_action(
                    feedback_remove_id(index),
                    copy::FEEDBACK_REMOVE,
                    press_if(
                        !form.locked(),
                        action_click(props.on_action, FeedbackAction::Remove(index)),
                    ),
                ))
                .into_any_element()
        })
        .collect()
}

fn log_preview(form: &FeedbackForm, props: &FeedbackDialogProps) -> Div {
    let lines = form.log_lines();
    let window = scrolled_rows(props.log_scroll, lines.len(), theme::LOG_ROW_PX);
    let rows = lines[window.clone()]
        .iter()
        .map(|line| log_row(SharedString::from(line.clone())).into_any_element())
        .collect();
    layout::column(layout::COMPACT).child(meta_text(copy::FEEDBACK_LOG_PREVIEW)).child(
        v_flex()
            .h(px(theme::FEEDBACK_LOG_VIEWPORT_PX))
            .px_2()
            .radius_md()
            .border_1()
            .border_color(rgb(theme::palette().control_border))
            .bg(rgb(theme::palette().surface_sunken))
            .child(virtual_list(
                FEEDBACK_LOG_LIST_ID,
                props.log_scroll,
                lines.len(),
                window,
                theme::LOG_ROW_PX,
                rows,
            )),
    )
}

fn attachments_section(form: &FeedbackForm, props: &FeedbackDialogProps) -> Div {
    let idle = form.pending() == FeedbackPending::Idle;
    let can_add = idle && form.attachment_slots() > 0;
    layout::column(layout::NORMAL)
        .child(section_title(copy::FEEDBACK_ATTACHMENTS))
        .child(
            layout::inline(layout::NORMAL)
                .child(text_action(
                    FEEDBACK_IMAGES_ID,
                    copy::FEEDBACK_ADD_IMAGES,
                    press_if(can_add, action_click(props.on_action, FeedbackAction::AddImages)),
                ))
                .child(meta_text(copy::FEEDBACK_IMAGE_HINT)),
        )
        .child(
            layout::inline(layout::NORMAL)
                .child(toggle(
                    FEEDBACK_LOGS_ID,
                    form.has_logs(),
                    press_if(
                        idle && (form.has_logs() || form.attachment_slots() > 0),
                        action_click(props.on_action, FeedbackAction::ToggleLogs),
                    ),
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
        layout::column(layout::COMPACT)
            .child(feedback_field_row(form, FeedbackField::Email, &props))
            .children(form.has_remembered_email().then(|| {
                div().flex().justify_end().child(text_action(
                    FEEDBACK_FORGET_EMAIL_ID,
                    copy::FEEDBACK_FORGET_EMAIL,
                    press_if(
                        !form.locked(),
                        action_click(props.on_action, FeedbackAction::ForgetEmail),
                    ),
                ))
            }))
    };
    dialog_panel(palette.border)
        .debug_selector(|| FEEDBACK_DIALOG_SELECTOR.to_owned())
        .w(px(theme::FEEDBACK_DIALOG_WIDTH_PX))
        .max_h_full()
        .overflow_hidden()
        .child(
            gpui_base::h_flex().justify_between().child(section_title(copy::FEEDBACK_TITLE)).child(
                text_action(
                    FEEDBACK_CLOSE_ID,
                    copy::FEEDBACK_CLOSE,
                    press_if(!form.locked(), action_click(props.on_action, FeedbackAction::Close)),
                ),
            ),
        )
        .child(muted_text(copy::FEEDBACK_PRIVACY))
        .child(anonymous_row(form, &props))
        .child(identity)
        .child(feedback_field_row(form, FeedbackField::Summary, &props))
        .child(feedback_field_row(form, FeedbackField::Description, &props))
        .child(kind_row(form, &props, cx))
        .child(attachments_section(form, &props))
        .child(div().flex().justify_end().child(button(
            ButtonKind::Primary,
            FEEDBACK_SEND_ID,
            send_label(form),
            press_if(form.can_send(), action_click(props.on_action, FeedbackAction::Submit)),
        )))
}

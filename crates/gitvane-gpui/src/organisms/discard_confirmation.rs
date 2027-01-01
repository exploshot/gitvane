use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
use gpui::prelude::*;
use std::rc::Rc;

use gpui::{AnyElement, App, ClickEvent, Div, SharedString, Window, div, px, rgb};

use crate::atoms::{
    ButtonKind, ClickHandler, ConfirmHint, ConfirmKeys, KeyAction, ScrollRegion,
    SharedClickHandler, button, focus_ring, muted_text, press_if, secondary_button, section_title,
};
use crate::copy;
use crate::element_ids::{
    ConfirmationIds, REVIEW_PREVIEW_INSTALL_CONFIRMATION, REVIEW_UNSENT_CONFIRMATION,
};
use crate::model::{ConsequenceView, ManagementConfirmation};
use crate::theme::{self, ThemeStyle};

pub(super) fn warning_slot(id: &'static str, lines: impl IntoIterator<Item = AnyElement>) -> Div {
    let suffix = crate::element_ids::REWRITE_WARNING_SUFFIX;
    div().h(px(theme::REWRITE_WARNING_HEIGHT_PX)).flex_shrink_0().child(
        layout::column(layout::NORMAL)
            .h_full()
            .scroll_y(SharedString::from(format!("{id}-{suffix}")))
            .children(lines),
    )
}

fn consequence_text(consequence: &ConsequenceView) -> Vec<AnyElement> {
    let danger = rgb(theme::palette().danger);
    let mut lines: Vec<AnyElement> =
        consequence.lines.iter().cloned().map(|line| muted_text(line).into_any_element()).collect();
    if !consequence.blockers.is_empty() {
        lines.push(
            muted_text(copy::CONSEQUENCE_BLOCKERS_HEADING).text_color(danger).into_any_element(),
        );
        lines.extend(
            consequence
                .blockers
                .iter()
                .cloned()
                .map(|blocker| muted_text(blocker).text_color(danger).into_any_element()),
        );
    }
    lines
}

pub fn danger_panel() -> Div {
    danger_surface().border_1().border_color(rgb(theme::palette().danger))
}

pub fn danger_tint_panel() -> Div {
    danger_surface().bg(theme::palette().failed_bg.rgba())
}

fn danger_surface() -> Div {
    layout::column(layout::NORMAL).p_3().radius_md()
}

pub fn discard_confirmation(
    ids: ConfirmationIds,
    title: &'static str,
    subject: &str,
    warning: &'static str,
    confirm_label: &'static str,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    let text = ManagementConfirmation {
        title,
        warning,
        confirm: confirm_label,
        subject: subject.to_owned(),
    };
    consequence_confirmation(ids, &text, &ConsequenceView::none(), true, on_confirm, on_cancel)
}

// no Ctrl/Cmd+Enter where nothing can be brought back
pub fn consequence_confirmation(
    ids: ConfirmationIds,
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    shortcut_enabled: bool,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    labelled_confirmation(
        ids,
        text,
        consequence,
        (ButtonKind::Secondary, copy::COMMON_CANCEL.as_str(), None),
        shortcut_enabled,
        on_confirm,
        on_cancel,
    )
}

pub fn preview_install_confirmation(
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> AnyElement {
    modal_around(discard_confirmation(
        REVIEW_PREVIEW_INSTALL_CONFIRMATION,
        copy::REVIEW_PREVIEW_INSTALL.as_str(),
        copy::REVIEW_PREVIEW_INSTALL_SUBJECT.as_str(),
        copy::REVIEW_PREVIEW_INSTALL_WARNING.as_str(),
        copy::REVIEW_PREVIEW_INSTALL.as_str(),
        on_confirm,
        on_cancel,
    ))
    .show()
}

pub fn unsent_confirmation(
    subject: String,
    on_discard: ClickHandler,
    on_keep: ClickHandler,
) -> AnyElement {
    let question = ManagementConfirmation {
        title: copy::REVIEW_UNSENT_TITLE.as_str(),
        warning: copy::REVIEW_UNSENT_WARNING.as_str(),
        confirm: copy::REVIEW_UNSENT_DISCARD.as_str(),
        subject,
    };
    modal_around(labelled_confirmation(
        REVIEW_UNSENT_CONFIRMATION,
        &question,
        &ConsequenceView::none(),
        (ButtonKind::Secondary, copy::REVIEW_UNSENT_KEEP.as_str(), None),
        false,
        on_discard,
        on_keep,
    ))
    .show()
}

pub fn labelled_confirmation(
    ids: ConfirmationIds,
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    (confirm_kind, cancel_label, alternative): (ButtonKind, &'static str, Option<AnyElement>),
    shortcut_enabled: bool,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    let on_confirm: SharedClickHandler = Rc::from(on_confirm);
    let on_cancel: SharedClickHandler = Rc::from(on_cancel);
    let confirmable = consequence.confirmable;
    let confirm_key: Option<KeyAction> = (confirmable && shortcut_enabled).then(|| {
        let on_confirm = Rc::clone(&on_confirm);
        Rc::new(move |window: &mut Window, cx: &mut App| {
            on_confirm(&ClickEvent::default(), window, cx)
        }) as KeyAction
    });
    let cancel_key: KeyAction = {
        let on_cancel = Rc::clone(&on_cancel);
        Rc::new(move |window, cx| on_cancel(&ClickEvent::default(), window, cx))
    };
    let panel = danger_panel()
        .debug_selector(|| ids.selector.to_owned())
        .bg(rgb(theme::palette().surface_raised))
        .child(section_title(text.title))
        .child(muted_text(SharedString::from(text.subject.clone())))
        .child(muted_text(text.warning))
        .children((!consequence.listed.is_empty()).then(|| {
            layout::column(layout::NORMAL)
                .h(px(theme::CONFIRMATION_LINES_MAX_HEIGHT_PX))
                .flex_shrink_0()
                .scroll_y(SharedString::from(format!("{}-listed", ids.selector)))
                .children(consequence.listed.iter().cloned().map(muted_text))
        }))
        .map(|panel| {
            let lines = consequence_text(consequence);
            if consequence.reserves_space {
                panel.child(warning_slot(ids.selector, lines))
            } else {
                panel.children((!lines.is_empty()).then(|| {
                    layout::column(layout::NORMAL)
                        .max_h(px(theme::CONFIRMATION_LINES_MAX_HEIGHT_PX))
                        .scroll_y_fit(format!("{}-lines", ids.selector))
                        .children(lines)
                }))
            }
        });

    let confirm_label = text.confirm;
    div().child(ConfirmKeys::new(ids.selector, confirm_key, cancel_key, move |focus| {
        panel
            .child(
                layout::row(layout::NORMAL)
                    .child(
                        button(
                            confirm_kind,
                            ids.confirm_id,
                            confirm_label,
                            press_if(confirmable, move |event, window, cx| {
                                on_confirm(event, window, cx)
                            }),
                        )
                        .when(confirmable && shortcut_enabled, |confirm| {
                            confirm.child(ConfirmHint)
                        }),
                    )
                    .child(focus_ring(
                        secondary_button(ids.cancel_id, cancel_label, move |event, window, cx| {
                            on_cancel(event, window, cx)
                        }),
                        focus,
                    ))
                    .child(div().flex_1())
                    .children(alternative),
            )
            .into_any_element()
    }))
}

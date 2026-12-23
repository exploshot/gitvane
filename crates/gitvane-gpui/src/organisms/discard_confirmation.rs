use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use std::rc::Rc;

use gpui::{AnyElement, App, ClickEvent, Div, SharedString, Window, div, px, rgb};

use crate::atoms::{
    ButtonKind, ClickHandler, ConfirmHint, ConfirmKeys, KeyAction, ScrollRegion,
    SharedClickHandler, button, focus_ring, muted_text, press_if, secondary_button, section_title,
};
use crate::copy;
use crate::element_ids::ConfirmationIds;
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
    let blocker_heading = (!consequence.blockers.is_empty()).then(|| {
        muted_text(copy::CONSEQUENCE_BLOCKERS_HEADING).text_color(danger).into_any_element()
    });
    consequence
        .lines
        .iter()
        .cloned()
        .map(|line| muted_text(line).into_any_element())
        .chain(blocker_heading)
        .chain(
            consequence
                .blockers
                .iter()
                .cloned()
                .map(move |blocker| muted_text(blocker).text_color(danger).into_any_element()),
        )
        .collect()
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
    consequence_confirmation(ids, &text, &ConsequenceView::none(), false, on_confirm, on_cancel)
}

pub fn consequence_confirmation(
    ids: ConfirmationIds,
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    reserve_warning: bool,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    labelled_confirmation(
        ids,
        text,
        consequence,
        reserve_warning,
        copy::CANCEL,
        on_confirm,
        on_cancel,
    )
}

pub fn labelled_confirmation(
    ids: ConfirmationIds,
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    reserve_warning: bool,
    cancel_label: &'static str,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    let on_confirm: SharedClickHandler = Rc::from(on_confirm);
    let on_cancel: SharedClickHandler = Rc::from(on_cancel);
    let confirmable = consequence.confirmable || consequence.prefer_revert;
    let confirm_key: Option<KeyAction> = confirmable.then(|| {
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
        .child(muted_text(text.warning));
    let panel = if reserve_warning {
        panel.child(warning_slot(ids.selector, consequence_text(consequence)))
    } else {
        panel.children(consequence_text(consequence))
    };

    let confirm_label = text.confirm;
    div().child(ConfirmKeys::new(ids.selector, confirm_key, cancel_key, move |focus| {
        panel
            .child(
                layout::row(layout::NORMAL)
                    .child(
                        button(
                            ButtonKind::Secondary,
                            ids.confirm_id,
                            confirm_label,
                            press_if(confirmable, move |event, window, cx| {
                                on_confirm(event, window, cx)
                            }),
                        )
                        .when(confirmable, |confirm| confirm.child(ConfirmHint)),
                    )
                    .child(focus_ring(
                        secondary_button(ids.cancel_id, cancel_label, move |event, window, cx| {
                            on_cancel(event, window, cx)
                        }),
                        focus,
                    )),
            )
            .into_any_element()
    }))
}

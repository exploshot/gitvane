use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use std::rc::Rc;

use gpui::{App, ClickEvent, Div, SharedString, Window, div, rgb};

use crate::atoms::{
    ButtonKind, ClickHandler, ConfirmHint, ConfirmKeys, KeyAction, SharedClickHandler, button,
    focus_ring, muted_text, press_if, secondary_button, section_title,
};
use crate::copy;
use crate::element_ids::ConfirmationIds;
use crate::model::{ConsequenceView, ManagementConfirmation};
use crate::theme::{self, ThemeStyle};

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
    consequence_confirmation(ids, &text, &ConsequenceView::none(), on_confirm, on_cancel)
}

pub fn consequence_confirmation(
    ids: ConfirmationIds,
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    labelled_confirmation(ids, text, consequence, copy::CANCEL, on_confirm, on_cancel)
}

pub fn labelled_confirmation(
    ids: ConfirmationIds,
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    cancel_label: &'static str,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    let danger = rgb(theme::palette().danger);
    let on_confirm: SharedClickHandler = Rc::from(on_confirm);
    let on_cancel: SharedClickHandler = Rc::from(on_cancel);
    let confirm_key: Option<KeyAction> = consequence.confirmable.then(|| {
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
        .children(consequence.lines.iter().cloned().map(muted_text))
        .children(
            (!consequence.blockers.is_empty())
                .then(|| muted_text(copy::CONSEQUENCE_BLOCKERS_HEADING).text_color(danger)),
        )
        .children(
            consequence
                .blockers
                .iter()
                .cloned()
                .map(|blocker| muted_text(blocker).text_color(danger)),
        );
    let confirm_label = text.confirm;
    let confirmable = consequence.confirmable;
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

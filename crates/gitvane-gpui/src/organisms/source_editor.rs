use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{muted_text, press_if, text_action};
use crate::copy;
use crate::element_ids::{
    FILE_VIEW_SELECTOR, SOURCE_CANCEL_ID, SOURCE_EDITOR_SELECTOR, SOURCE_RELOAD_ID, SOURCE_SAVE_ID,
};
use crate::theme;

pub type SourceAction = Rc<dyn Fn(&mut App)>;

#[derive(Clone, Copy)]
pub struct SourceActions<'a> {
    pub on_save: &'a SourceAction,
    pub on_cancel: &'a SourceAction,
    pub on_reload: &'a SourceAction,
}

pub struct SourceEditor<'a> {
    pub path: &'a str,
    pub input: AnyElement,
    pub dirty: bool,
    pub saving: bool,
    pub stale: bool,
    pub actions: Option<SourceActions<'a>>,
}

fn action(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    run: &SourceAction,
) -> Stateful<Div> {
    let run = Rc::clone(run);
    text_action(id, label, press_if(enabled, move |_, _, cx| run(cx)))
}

pub fn source_editor(props: SourceEditor) -> Div {
    let note = match (props.saving, props.dirty) {
        (true, _) => Some(copy::SOURCE_SAVING),
        (false, true) => Some(copy::SOURCE_DIRTY),
        (false, false) => None,
    };
    let actions = props.actions.map(|handlers| {
        let can_save = props.dirty && !props.saving;
        layout::row(layout::LOOSE)
            .children(props.stale.then(|| {
                action(SOURCE_RELOAD_ID, copy::SOURCE_RELOAD.as_str(), true, handlers.on_reload)
            }))
            .child(action(SOURCE_SAVE_ID, copy::SOURCE_SAVE.as_str(), can_save, handlers.on_save))
            .child(action(
                SOURCE_CANCEL_ID,
                copy::SOURCE_CANCEL.as_str(),
                !props.saving,
                handlers.on_cancel,
            ))
    });
    let selector = match props.actions {
        Some(_) => SOURCE_EDITOR_SELECTOR,
        None => FILE_VIEW_SELECTOR,
    };
    div()
        .debug_selector(|| selector.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .gap_2()
        .p_3()
        .child(muted_text(SharedString::from(copy::source_label(props.path))))
        .child(
            div()
                .flex_1()
                .min_h(px(theme::SOURCE_EDITOR_MIN_HEIGHT_PX))
                .overflow_hidden()
                .child(props.input),
        )
        .child(
            gpui_base::h_flex()
                .justify_between()
                .text_color(rgb(theme::palette().text_muted))
                .child(div().children(note))
                .children(actions),
        )
}

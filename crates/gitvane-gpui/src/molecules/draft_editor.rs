use gpui::prelude::*;
use gpui::{Div, ElementId, KeyDownEvent, SharedString, div};

use crate::atoms::{
    ActionHandler, ButtonKind, TooltipExt, action_click, button, edit_action, text_input,
};
use crate::element_ids::KEY_ESCAPE;
use crate::theme;
use gpui_base::v_flex;

pub struct DraftEditorIds {
    pub field: ElementId,
    pub save: ElementId,
    pub cancel: ElementId,
}

pub struct DraftEditorCopy {
    pub placeholder: &'static str,
    pub save: &'static str,
    pub cancel: &'static str,
}

pub struct DraftEditorState<'a> {
    pub buffer: &'a str,
    pub blocked: Option<&'static str>,
    pub busy: bool,
}

pub struct DraftEditorActions<A> {
    pub type_text: fn(String) -> A,
    pub save: A,
    pub cancel: A,
}

pub struct DraftEditor<'a, A> {
    pub ids: DraftEditorIds,
    pub copy: DraftEditorCopy,
    pub state: DraftEditorState<'a>,
    pub actions: DraftEditorActions<A>,
}

pub fn draft_editor<A: Clone + 'static>(
    editor: DraftEditor<'_, A>,
    on_action: &ActionHandler<A>,
) -> Div {
    let DraftEditor { ids, copy, state, actions } = editor;
    let dismiss = std::rc::Rc::clone(on_action);
    let dismissal = actions.cancel.clone();
    v_flex()
        .gap_2()
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == KEY_ESCAPE {
                dismiss(dismissal.clone(), cx);
            }
        })
        .child(
            text_input(
                ids.field,
                state.buffer,
                copy.placeholder,
                edit_action(on_action, actions.type_text),
            )
            .multiline(theme::REVIEW_PENDING_EDIT_HEIGHT_PX)
            .tab_navigates()
            .autofocus(true)
            .readonly(state.busy)
            .invalid(state.blocked.is_some()),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    button(
                        ButtonKind::Primary,
                        ids.save,
                        SharedString::from(copy.save),
                        state.blocked.is_none() && !state.busy,
                        action_click(on_action, actions.save),
                    )
                    .when_some(state.blocked, |save, reason| save.hint(reason)),
                )
                .child(button(
                    ButtonKind::Secondary,
                    ids.cancel,
                    SharedString::from(copy.cancel),
                    !state.busy,
                    action_click(on_action, actions.cancel),
                )),
        )
}

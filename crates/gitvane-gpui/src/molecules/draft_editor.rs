use gpui::prelude::*;
use gpui::{Div, ElementId, KeyDownEvent, div};

use crate::atoms::{
    ActionHandler, ButtonKind, ConfirmHint, TooltipExt, action_click, button, edit_action,
    press_if, text_input,
};
use crate::element_ids::KEY_ESCAPE;
use crate::model::SyntaxLanguage;
use crate::shortcuts::{ConfirmDialog, DIALOG_CONTEXT};
use gpui_base::v_flex;

pub struct DraftEditor<'a, A> {
    pub field: ElementId,
    pub save_id: ElementId,
    pub cancel_id: ElementId,
    pub placeholder: &'static str,
    pub save_label: &'static str,
    pub cancel_label: &'static str,
    pub buffer: &'a str,
    pub height_px: f32,
    pub blocked: Option<&'static str>,
    pub busy: bool,
    pub readonly: bool,
    pub language: Option<SyntaxLanguage>,
    pub type_text: fn(String) -> A,
    pub save: A,
    pub cancel: A,
    pub extra: Option<DraftEditorExtra<A>>,
}

pub struct DraftEditorExtra<A> {
    pub id: ElementId,
    pub label: &'static str,
    pub action: A,
}

pub fn draft_editor<A: Clone + 'static>(
    editor: DraftEditor<'_, A>,
    on_action: &ActionHandler<A>,
) -> Div {
    let dismiss = std::rc::Rc::clone(on_action);
    let dismissal = editor.cancel.clone();
    let busy = editor.busy;
    let submit = std::rc::Rc::clone(on_action);
    let submission = editor.save.clone();
    let submittable = editor.blocked.is_none() && !busy;
    v_flex()
        .gap_2()
        .key_context(DIALOG_CONTEXT)
        .on_action(move |_: &ConfirmDialog, _, cx| {
            if submittable {
                submit(submission.clone(), cx);
            }
        })
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == KEY_ESCAPE && !busy {
                dismiss(dismissal.clone(), cx);
                cx.stop_propagation();
            }
        })
        .child(
            text_input(
                editor.field,
                editor.buffer,
                editor.placeholder,
                edit_action(on_action, editor.type_text),
            )
            .multiline(editor.height_px)
            .tab_navigates()
            .autofocus(true)
            .readonly(editor.readonly)
            .language(editor.language)
            .invalid(editor.blocked.is_some() && !editor.buffer.trim().is_empty()),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    button(
                        ButtonKind::Primary,
                        editor.save_id,
                        editor.save_label,
                        press_if(
                            editor.blocked.is_none() && !busy,
                            action_click(on_action, editor.save),
                        ),
                    )
                    .when_some(editor.blocked.filter(|_| !busy), |save, reason| save.hint(reason))
                    .when(!busy, |save| save.child(ConfirmHint)),
                )
                .children(editor.extra.map(|extra| {
                    button(
                        ButtonKind::Secondary,
                        extra.id,
                        extra.label,
                        press_if(
                            editor.blocked.is_none() && !busy,
                            action_click(on_action, extra.action),
                        ),
                    )
                }))
                .child(button(
                    ButtonKind::Secondary,
                    editor.cancel_id,
                    editor.cancel_label,
                    press_if(!busy, action_click(on_action, editor.cancel)),
                )),
        )
}

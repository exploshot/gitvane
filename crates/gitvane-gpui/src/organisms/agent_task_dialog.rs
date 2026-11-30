use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, deferred, div};

use crate::atoms::{
    ActionHandler, ButtonKind, SurfaceVariant, action_click, button, edit_action, muted_text,
    section_title, surface, text_input,
};
use crate::copy;
use crate::element_ids::{
    AGENT_TASK_CANCEL_ID, AGENT_TASK_DIALOG_SELECTOR, AGENT_TASK_INSTRUCTIONS_ID,
    AGENT_TASK_START_ID, AGENT_TASK_TITLE_ID, KEY_ESCAPE, agent_task_kind_id,
};
use crate::model::{AgentRunAction, AgentTaskDraft, TASK_KINDS, TaskField, TaskKindOption};
use crate::molecules::{disabled_radio_row, labeled_input, radio_row};
use crate::organisms::modal_frame_sized;
use crate::theme;
use gpui_base::v_flex;

fn kind_row(option: &TaskKindOption) -> gpui::Stateful<Div> {
    let id = agent_task_kind_id(option.slug);
    match option.unavailable {
        Some(reason) => disabled_radio_row(id, option.label, SharedString::from(reason)),
        None => radio_row(
            id,
            option.label,
            Some(SharedString::from(option.detail)),
            true,
            Box::new(|_, _, _| {}),
        ),
    }
}

fn task_field(
    draft: &AgentTaskDraft,
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    field: TaskField,
    min_height_px: f32,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    labeled_input(
        label,
        text_input(
            id,
            draft.text(field),
            placeholder,
            edit_action(on_action, move |text| AgentRunAction::EditTask(field, text)),
        )
        .multiline_when(field == TaskField::Instructions, min_height_px)
        .autofocus(field == focus_field(draft)),
    )
}

fn focus_field(draft: &AgentTaskDraft) -> TaskField {
    if draft.is_rerun() { TaskField::Instructions } else { TaskField::Title }
}

fn task_panel(draft: &AgentTaskDraft, on_action: &ActionHandler<AgentRunAction>) -> Div {
    let title =
        if draft.is_rerun() { copy::AGENT_TASK_RERUN_TITLE } else { copy::AGENT_TASK_TITLE };
    surface(SurfaceVariant::Menu)
        .debug_selector(|| AGENT_TASK_DIALOG_SELECTOR.to_owned())
        .gap_2()
        .child(section_title(title))
        .child(v_flex().children(TASK_KINDS.iter().map(kind_row)))
        .child(task_field(
            draft,
            AGENT_TASK_TITLE_ID,
            copy::AGENT_TASK_TITLE_LABEL,
            copy::AGENT_TASK_TITLE_PLACEHOLDER,
            TaskField::Title,
            theme::SETTINGS_TEXT_MIN_HEIGHT_PX,
            on_action,
        ))
        .child(task_field(
            draft,
            AGENT_TASK_INSTRUCTIONS_ID,
            copy::AGENT_TASK_INSTRUCTIONS_LABEL,
            copy::AGENT_TASK_INSTRUCTIONS_PLACEHOLDER,
            TaskField::Instructions,
            theme::FLOW_RUN_BRIEF_MIN_HEIGHT_PX,
            on_action,
        ))
        .child(muted_text(copy::AGENT_TASK_NOTE))
        .children(draft.blocker().map(muted_text))
        .child(
            div()
                .flex()
                .justify_end()
                .gap_3()
                .child(button(
                    ButtonKind::Secondary,
                    AGENT_TASK_CANCEL_ID,
                    copy::AGENT_TASK_CANCEL,
                    true,
                    action_click(on_action, AgentRunAction::CloseTask),
                ))
                .child(button(
                    ButtonKind::Primary,
                    AGENT_TASK_START_ID,
                    copy::AGENT_TASK_START,
                    draft.blocker().is_none(),
                    action_click(on_action, AgentRunAction::SubmitTask),
                )),
        )
}

pub fn agent_task_dialog(
    draft: Option<&AgentTaskDraft>,
    on_action: &ActionHandler<AgentRunAction>,
) -> Option<AnyElement> {
    draft.map(|draft| {
        let dismiss = Rc::clone(on_action);
        deferred(
            modal_frame_sized(task_panel(draft, on_action), theme::AGENT_TASK_MODAL_WIDTH_PX)
                .bg(theme::MODAL_SCRIM.rgba())
                .on_key_down(move |event, _, cx| {
                    if event.keystroke.key == KEY_ESCAPE {
                        dismiss(AgentRunAction::CloseTask, cx);
                    }
                }),
        )
        .with_priority(1)
        .into_any_element()
    })
}

use std::path::Path;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, SharedString, deferred};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, SurfaceVariant, action_click, button, dialog_actions, edit_action,
    muted_text, section_title, surface, text_input,
};
use crate::copy;
use crate::element_ids::{
    AGENT_TASK_BASE_ID, AGENT_TASK_BRANCH_ID, AGENT_TASK_CANCEL_ID, AGENT_TASK_DIALOG_SELECTOR,
    AGENT_TASK_HEAD_ID, AGENT_TASK_INSTRUCTIONS_ID, AGENT_TASK_START_ID, AGENT_TASK_TITLE_ID,
    agent_task_kind_id,
};
use crate::model::{
    AgentRunAction, AgentTaskDraft, REVIEW_TARGET_KINDS, ReviewTargetKind, TASK_KINDS, TaskField,
    TaskKind, TaskKindOption,
};
use crate::molecules::{disabled_radio_row, inspector_field_row, labeled_input, radio_row};
use crate::organisms::{FocusTrap, modal_frame_sized};
use crate::theme;

fn kind_row(
    option: &TaskKindOption,
    draft: &AgentTaskDraft,
    on_action: &ActionHandler<AgentRunAction>,
) -> gpui::Stateful<Div> {
    let id = agent_task_kind_id(option.slug);
    let detail = SharedString::from(option.detail);
    if option.enabled {
        radio_row(
            id,
            option.label,
            Some(detail),
            draft.kind() == option.kind,
            Box::new(action_click(on_action, AgentRunAction::SetTaskKind(option.kind))),
        )
    } else {
        disabled_radio_row(id, option.label, detail)
    }
}

fn task_field(
    draft: &AgentTaskDraft,
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    field: TaskField,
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
        .multiline_when(field == TaskField::Instructions, theme::FLOW_RUN_BRIEF_MIN_HEIGHT_PX)
        .autofocus((field == TaskField::Instructions) == draft.is_rerun()),
    )
}

fn target_field(
    draft: &AgentTaskDraft,
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    field: TaskField,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    labeled_input(
        label,
        text_input(
            id,
            draft.text(field),
            placeholder,
            edit_action(on_action, move |text| AgentRunAction::EditTask(field, text)),
        ),
    )
}

fn review_target_picker(draft: &AgentTaskDraft, on_action: &ActionHandler<AgentRunAction>) -> Div {
    let fields = match draft.review_target_kind() {
        ReviewTargetKind::Branch => v_flex().child(target_field(
            draft,
            AGENT_TASK_BRANCH_ID,
            copy::AGENT_TASK_BRANCH_LABEL,
            copy::AGENT_TASK_BRANCH_PLACEHOLDER,
            TaskField::ReviewBranch,
            on_action,
        )),
        ReviewTargetKind::CommitRange => v_flex()
            .gap_2()
            .child(target_field(
                draft,
                AGENT_TASK_BASE_ID,
                copy::AGENT_TASK_BASE_LABEL,
                copy::AGENT_TASK_OID_PLACEHOLDER,
                TaskField::ReviewBase,
                on_action,
            ))
            .child(target_field(
                draft,
                AGENT_TASK_HEAD_ID,
                copy::AGENT_TASK_HEAD_LABEL,
                copy::AGENT_TASK_OID_PLACEHOLDER,
                TaskField::ReviewHead,
                on_action,
            )),
    };
    v_flex()
        .gap_2()
        .child(section_title(copy::AGENT_TASK_TARGET_LABEL))
        .children(REVIEW_TARGET_KINDS.iter().map(|option| {
            radio_row(
                agent_task_kind_id(option.slug),
                option.label,
                None,
                draft.review_target_kind() == option.mode,
                Box::new(action_click(on_action, AgentRunAction::SetReviewTargetKind(option.mode))),
            )
        }))
        .child(fields)
}

fn task_panel(
    draft: &AgentTaskDraft,
    repository: &Path,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let title =
        if draft.is_rerun() { copy::AGENT_RUN_CONTROL_RUN_AGAIN } else { copy::AGENT_TASK_TITLE };
    surface(SurfaceVariant::Menu)
        .debug_selector(|| AGENT_TASK_DIALOG_SELECTOR.to_owned())
        .gap_2()
        .child(section_title(title))
        .child(inspector_field_row(
            copy::AGENT_RUN_FACT_REPOSITORY,
            repository.display().to_string(),
            None,
        ))
        .children(TASK_KINDS.iter().map(|option| kind_row(option, draft, on_action)))
        .children(
            (draft.kind() == TaskKind::Reviewer).then(|| review_target_picker(draft, on_action)),
        )
        .child(task_field(
            draft,
            AGENT_TASK_TITLE_ID,
            copy::AGENT_TASK_TITLE_LABEL,
            copy::AGENT_TASK_TITLE_PLACEHOLDER,
            TaskField::Title,
            on_action,
        ))
        .child(task_field(
            draft,
            AGENT_TASK_INSTRUCTIONS_ID,
            copy::AGENT_TASK_INSTRUCTIONS_LABEL,
            copy::AGENT_TASK_INSTRUCTIONS_PLACEHOLDER,
            TaskField::Instructions,
            on_action,
        ))
        .child(muted_text(copy::AGENT_TASK_NOTE))
        .children(draft.blocker().map(muted_text))
        .child(dialog_actions(
            button(
                ButtonKind::Secondary,
                AGENT_TASK_CANCEL_ID,
                copy::AGENT_TASK_CANCEL,
                true,
                action_click(on_action, AgentRunAction::CloseTask),
            ),
            button(
                ButtonKind::Primary,
                AGENT_TASK_START_ID,
                copy::AGENT_TASK_START,
                draft.can_start(),
                action_click(on_action, AgentRunAction::SubmitTask),
            ),
        ))
}

pub fn agent_task_dialog(
    task: Option<(&AgentTaskDraft, &Path)>,
    focus: &FocusHandle,
    on_action: &ActionHandler<AgentRunAction>,
) -> Option<AnyElement> {
    task.map(|(draft, repository)| {
        let dismiss = Rc::clone(on_action);
        deferred(
            modal_frame_sized(
                task_panel(draft, repository, on_action),
                theme::AGENT_TASK_MODAL_WIDTH_PX,
            )
            .bg(theme::MODAL_SCRIM.rgba())
            .trap_focus(focus)
            .on_escape(move |_, _, cx| dismiss(AgentRunAction::CloseTask, cx)),
        )
        .with_priority(1)
        .into_any_element()
    })
}

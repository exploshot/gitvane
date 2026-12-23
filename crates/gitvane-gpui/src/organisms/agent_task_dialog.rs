use crate::molecules::content_layout as layout;
use std::path::Path;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, SharedString, div, px};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_click, button, edit_action, muted_text,
    press_if, secondary_button, section_title, text_input,
};
use crate::copy;
use crate::element_ids::{
    AGENT_TASK_ACCOUNT_ID, AGENT_TASK_BASE_BRANCH_ID, AGENT_TASK_BASE_CLEAR_ID, AGENT_TASK_BASE_ID,
    AGENT_TASK_BRANCH_ID, AGENT_TASK_CANCEL_ID, AGENT_TASK_DIALOG_BODY_ID,
    AGENT_TASK_DIALOG_SELECTOR, AGENT_TASK_HEAD_ID, AGENT_TASK_INSTRUCTIONS_ID,
    AGENT_TASK_START_ID, AGENT_TASK_TITLE_ID, agent_task_kind_id,
};
use crate::model::{
    AgentRunAction, AgentTaskDraft, REVIEW_TARGET_KINDS, ReviewTargetKind, RunAccount,
    TASK_FIELD_COUNT, TASK_KINDS, TaskField, TaskKind, TaskKindOption, account_name,
};
use crate::molecules::{
    FocusTrap, SelectState, disabled_radio_row, inspector_field_row, labeled_input, radio_row,
    select_row,
};
use crate::organisms::{ModalSections, ModalShell, modal_bar, modal_footer, modal_shell};
use crate::theme;

fn kind_row(
    option: &TaskKindOption,
    draft: &AgentTaskDraft,
    on_action: &ActionHandler<AgentRunAction>,
) -> gpui::Stateful<Div> {
    let id = agent_task_kind_id(option.slug);
    let detail = SharedString::from(option.detail);
    if option.enabled {
        let selected = draft.kind().same_row(option.kind);
        let kind = if selected { draft.kind() } else { option.kind };
        radio_row(
            id,
            option.label,
            Some(detail),
            selected,
            Box::new(action_click(on_action, AgentRunAction::SetTaskKind(kind))),
        )
    } else {
        disabled_radio_row(id, option.label, detail)
    }
}

const FIELD_COPY: [(&str, &str, &str); TASK_FIELD_COUNT] = [
    (AGENT_TASK_TITLE_ID, copy::AGENT_TASK_TITLE_LABEL, copy::AGENT_TASK_TITLE_PLACEHOLDER),
    (
        AGENT_TASK_INSTRUCTIONS_ID,
        copy::AGENT_TASK_INSTRUCTIONS_LABEL,
        copy::AGENT_TASK_INSTRUCTIONS_PLACEHOLDER,
    ),
    (AGENT_TASK_BRANCH_ID, copy::AGENT_TASK_BRANCH_LABEL, copy::AGENT_TASK_BRANCH_PLACEHOLDER),
    (AGENT_TASK_BASE_ID, copy::AGENT_TASK_BASE_LABEL, copy::AGENT_TASK_OID_PLACEHOLDER),
    (AGENT_TASK_HEAD_ID, copy::AGENT_TASK_HEAD_LABEL, copy::AGENT_TASK_OID_PLACEHOLDER),
];

fn task_field(
    draft: &AgentTaskDraft,
    field: TaskField,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let (id, label, placeholder) = FIELD_COPY[field as usize];
    labeled_input(
        label,
        text_input(
            id,
            draft.text(field),
            placeholder,
            edit_action(on_action, move |text| AgentRunAction::EditTask(field, text)),
        )
        .multiline_when(field == TaskField::Instructions, theme::FLOW_RUN_BRIEF_MIN_HEIGHT_PX)
        .autofocus(field == TaskField::Title),
    )
}

fn review_target_picker(
    draft: &AgentTaskDraft,
    target: ReviewTargetKind,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let fields: &[TaskField] = match target {
        ReviewTargetKind::Branch => &[TaskField::ReviewBranch],
        ReviewTargetKind::CommitRange => &[TaskField::ReviewBase, TaskField::ReviewHead],
    };
    layout::column(layout::NORMAL)
        .child(section_title(copy::AGENT_TASK_TARGET_LABEL))
        .children(REVIEW_TARGET_KINDS.iter().map(|option| {
            radio_row(
                agent_task_kind_id(option.slug),
                option.label,
                None,
                target == option.mode,
                Box::new(action_click(
                    on_action,
                    AgentRunAction::SetTaskKind(TaskKind::Reviewer(option.mode)),
                )),
            )
        }))
        .children(fields.iter().map(|field| task_field(draft, *field, on_action)))
}

fn base_branch_select(draft: &AgentTaskDraft, on_action: &ActionHandler<AgentRunAction>) -> Div {
    let enabled = !draft.branches().is_empty();
    let value = match draft.base_branch() {
        Some(branch) => branch,
        None => copy::AGENT_TASK_BASE_BRANCH_DETACHED,
    };
    select_row(
        AGENT_TASK_BASE_BRANCH_ID,
        copy::AGENT_TASK_BASE_BRANCH_LABEL,
        value.to_owned(),
        SelectState { open: draft.branch_menu(), enabled },
        AgentRunAction::SetTaskBranchMenu,
        draft
            .branches()
            .iter()
            .map(|branch| (branch.clone(), AgentRunAction::PickTaskBranch(branch.clone())))
            .collect(),
        on_action,
    )
}

fn account_select(
    draft: &AgentTaskDraft,
    accounts: &[RunAccount],
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let value = match draft.account() {
        Some(id) => account_name(accounts, id),
        None => copy::RUN_ACCOUNT_AUTOMATIC,
    };
    let automatic = (copy::RUN_ACCOUNT_AUTOMATIC.to_owned(), AgentRunAction::PickTaskAccount(None));
    let choices = accounts.iter().map(|account| {
        (account.name.clone(), AgentRunAction::PickTaskAccount(Some(account.id.clone())))
    });
    select_row(
        AGENT_TASK_ACCOUNT_ID,
        copy::RUN_ACCOUNT_LABEL,
        value.to_owned(),
        SelectState { open: draft.account_menu(), enabled: true },
        AgentRunAction::SetTaskAccountMenu,
        std::iter::once(automatic).chain(choices).collect(),
        on_action,
    )
}

fn blocker_row(blocker: Option<&'static str>) -> Div {
    div()
        .h(px(theme::REWRITE_WARNING_LINE_HEIGHT_PX))
        .flex_shrink_0()
        .children(blocker.map(muted_text))
}

fn task_body(
    draft: &AgentTaskDraft,
    accounts: &[RunAccount],
    repository: &Path,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let fields = layout::column(layout::NORMAL)
        .child(inspector_field_row(
            copy::AGENT_RUN_FACT_REPOSITORY,
            copy::home_relative(repository),
            None,
        ))
        .children(draft.base().map(|base| {
            inspector_field_row(
                copy::AGENT_TASK_BASE_WORKTREE_LABEL,
                base.label(),
                Some(secondary_button(
                    AGENT_TASK_BASE_CLEAR_ID,
                    copy::AGENT_TASK_BASE_CLEAR,
                    action_click(on_action, AgentRunAction::ClearTaskBase),
                )),
            )
        }))
        .child(base_branch_select(draft, on_action))
        .child(account_select(draft, accounts, on_action))
        .children(
            [TaskField::Title, TaskField::Instructions]
                .map(|field| task_field(draft, field, on_action)),
        )
        .children(TASK_KINDS.iter().map(|option| kind_row(option, draft, on_action)))
        .children(match draft.kind() {
            TaskKind::Reviewer(target) => Some(review_target_picker(draft, target, on_action)),
            TaskKind::Feature | TaskKind::Conflict => None,
        })
        .child(muted_text(copy::AGENT_TASK_NOTE))
        .child(blocker_row(draft.blocker()));
    v_flex()
        .flex_1()
        .min_h_0()
        .p_3()
        .child(fields.flex_1().min_h_0().scroll_y(AGENT_TASK_DIALOG_BODY_ID))
}

fn task_footer(draft: &AgentTaskDraft, on_action: &ActionHandler<AgentRunAction>) -> Div {
    modal_footer()
        .child(div().flex_1())
        .child(button(
            ButtonKind::Secondary,
            AGENT_TASK_CANCEL_ID,
            copy::CANCEL,
            press_if(!draft.is_pending(), action_click(on_action, AgentRunAction::CloseTask)),
        ))
        .child(button(
            ButtonKind::Primary,
            AGENT_TASK_START_ID,
            copy::AGENT_TASK_START,
            press_if(draft.can_start(), action_click(on_action, AgentRunAction::SubmitTask)),
        ))
}

pub fn agent_task_dialog(
    task: Option<(&AgentTaskDraft, &Path)>,
    accounts: &[RunAccount],
    focus: &FocusHandle,
    on_action: &ActionHandler<AgentRunAction>,
) -> Option<AnyElement> {
    task.map(|(draft, repository)| {
        let dismiss = Rc::clone(on_action);
        modal_shell(
            &ModalShell {
                selector: AGENT_TASK_DIALOG_SELECTOR,
                width_px: theme::AGENT_TASK_MODAL_WIDTH_PX,
                height_px: theme::AGENT_TASK_MODAL_HEIGHT_PX,
                focus,
            },
            ModalSections {
                header: modal_bar().child(section_title(copy::AGENT_TASK_TITLE)),
                toolbar: div(),
                body: task_body(draft, accounts, repository, on_action),
                footer: task_footer(draft, on_action),
            },
            move |_: &KeyDownEvent, _, cx| dismiss(AgentRunAction::CloseTask, cx),
        )
    })
}

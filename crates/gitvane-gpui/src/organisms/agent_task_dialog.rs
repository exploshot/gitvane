use crate::molecules::content_layout as layout;
use std::path::Path;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, div, px};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, TextInput, action_click, button, edit_action,
    muted_text, press_if, secondary_button, section_title, text_input,
};
use crate::copy;
use crate::element_ids::{
    AGENT_TASK_ACCOUNT_ID, AGENT_TASK_BASE_BRANCH_ID, AGENT_TASK_BASE_CLEAR_ID, AGENT_TASK_BASE_ID,
    AGENT_TASK_BASE_PICK_ID, AGENT_TASK_BRANCH_ID, AGENT_TASK_CANCEL_ID, AGENT_TASK_DIALOG_BODY_ID,
    AGENT_TASK_DIALOG_SELECTOR, AGENT_TASK_HEAD_ID, AGENT_TASK_HEAD_PICK_ID,
    AGENT_TASK_INSTRUCTIONS_ID, AGENT_TASK_ROLE_KEY, AGENT_TASK_START_ID, AGENT_TASK_TITLE_ID,
    agent_task_kind_id,
};
use crate::model::{
    AgentRunAction, AgentTaskDraft, BranchSlot, REVIEW_TARGET_KINDS, ReviewTargetKind, RunAccount,
    TASK_FIELD_COUNT, TASK_KINDS, TaskField, TaskKind, TaskKindOption, account_name,
};
use crate::molecules::{
    SelectState, branch_select, explained_heading, inspector_field_row, labeled_input, radio_row,
    select_row,
};
use crate::organisms::{ModalSections, ModalShell, modal_bar, modal_footer, modal_shell};
use crate::theme;

fn kind_row(
    option: &TaskKindOption,
    draft: &AgentTaskDraft,
    on_action: &ActionHandler<AgentRunAction>,
) -> gpui::Stateful<Div> {
    let selected = draft.kind().same_row(option.kind);
    let kind = if selected { draft.kind() } else { option.kind };
    radio_row(
        agent_task_kind_id(option.slug),
        option.label,
        None,
        selected,
        Box::new(action_click(on_action, AgentRunAction::SetTaskKind(kind))),
    )
}

const FIELD_COPY: [(&str, &str, &str); TASK_FIELD_COUNT] = [
    (AGENT_TASK_TITLE_ID, copy::AGENT_TASK_TITLE_LABEL, copy::AGENT_TASK_TITLE_PLACEHOLDER),
    (
        AGENT_TASK_INSTRUCTIONS_ID,
        copy::AGENT_TASK_INSTRUCTIONS_LABEL,
        copy::AGENT_TASK_INSTRUCTIONS_PLACEHOLDER,
    ),
    (AGENT_TASK_BASE_ID, copy::AGENT_TASK_BASE_LABEL, copy::AGENT_TASK_REVISION_PLACEHOLDER),
    (AGENT_TASK_HEAD_ID, copy::AGENT_TASK_HEAD_LABEL, copy::AGENT_TASK_REVISION_PLACEHOLDER),
];

fn task_input(
    draft: &AgentTaskDraft,
    field: TaskField,
    on_action: &ActionHandler<AgentRunAction>,
) -> TextInput {
    let (id, _, placeholder) = FIELD_COPY[field as usize];
    text_input(
        id,
        draft.text(field),
        placeholder,
        edit_action(on_action, move |text| AgentRunAction::EditTask(field, text)),
    )
}

fn task_field(
    draft: &AgentTaskDraft,
    field: TaskField,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let (_, label, _) = FIELD_COPY[field as usize];
    labeled_input(
        label,
        task_input(draft, field, on_action)
            .multiline_when(field == TaskField::Instructions, theme::FLOW_RUN_BRIEF_MIN_HEIGHT_PX)
            .autofocus(field == TaskField::Title),
    )
}

fn task_branch_select(
    draft: &AgentTaskDraft,
    slot: BranchSlot,
    (selector, label): (&'static str, Option<&'static str>),
    (chosen, unchosen): (Option<&str>, Option<&'static str>),
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    branch_select(
        (selector, label),
        (chosen, unchosen),
        draft.branches(),
        SelectState { open: draft.branch_menu(slot), enabled: true },
        (
            move |open| AgentRunAction::SetTaskBranchMenu(slot, open),
            move |name| AgentRunAction::PickTaskBranch(slot, name),
        ),
        on_action,
    )
}

fn revision_field(
    draft: &AgentTaskDraft,
    (field, pick_id): (TaskField, &'static str),
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let (_, label, _) = FIELD_COPY[field as usize];
    let typed = draft.text(field);
    let picked = draft.branches().iter().any(|branch| branch == typed).then_some(typed);
    let pick = task_branch_select(
        draft,
        BranchSlot::Field(field),
        (pick_id, None),
        (picked, None),
        on_action,
    );
    labeled_input(
        label,
        layout::inline(layout::NORMAL)
            .child(layout::flexible().child(task_input(draft, field, on_action)))
            .child(pick.flex_none().w(px(theme::SETTINGS_CONTROL_WIDTH_PX))),
    )
}

fn review_target_picker(
    draft: &AgentTaskDraft,
    target: ReviewTargetKind,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let fields = match target {
        ReviewTargetKind::Branch => vec![task_branch_select(
            draft,
            BranchSlot::Review,
            (AGENT_TASK_BRANCH_ID, Some(copy::AGENT_TASK_BRANCH_LABEL)),
            (draft.review_branch(), None),
            on_action,
        )],
        ReviewTargetKind::CommitRange => [
            (TaskField::ReviewBase, AGENT_TASK_BASE_PICK_ID),
            (TaskField::ReviewHead, AGENT_TASK_HEAD_PICK_ID),
        ]
        .map(|field| revision_field(draft, field, on_action))
        .into(),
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
        .children(fields)
}

fn base_branch_select(draft: &AgentTaskDraft, on_action: &ActionHandler<AgentRunAction>) -> Div {
    task_branch_select(
        draft,
        BranchSlot::Base,
        (AGENT_TASK_BASE_BRANCH_ID, Some(copy::AGENT_TASK_BASE_BRANCH_LABEL)),
        (draft.base_branch(), Some(copy::AGENT_TASK_BASE_BRANCH_DETACHED)),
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
        .child(explained_heading(
            AGENT_TASK_ROLE_KEY,
            copy::AGENT_TASK_ROLE_LABEL,
            &copy::AGENT_TASK_ROLE_ABOUT,
        ))
        .children(TASK_KINDS.iter().map(|option| kind_row(option, draft, on_action)))
        .children(match draft.kind() {
            TaskKind::Reviewer(target) => Some(review_target_picker(draft, target, on_action)),
            TaskKind::Feature => None,
        });
    v_flex()
        .flex_1()
        .min_h_0()
        .p_3()
        .child(fields.flex_1().min_h_0().scroll_y(AGENT_TASK_DIALOG_BODY_ID))
}

fn task_footer(draft: &AgentTaskDraft, on_action: &ActionHandler<AgentRunAction>) -> Div {
    modal_footer()
        .child(div().flex_1().min_w_0().children(draft.blocker().map(muted_text)))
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

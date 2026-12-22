use std::path::Path;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, px};
use shared_types::multiplan::{MultiplanEdit, MultiplanPatchOp, MultiplanSize};

use crate::atoms::{
    ActionHandler, ButtonKind, ClickHandler, IconButtonKind, IconName, ScrollRegion, action_click,
    button, edit_action, icon_button, inline_row, meta_text, muted_text, press, press_if,
    section_title, tab_reachable, text_input, toggle, typing_in_field,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_CHOICE_PREFIX, MULTIPLAN_CHOICES_ID, MULTIPLAN_EDITOR_SELECTOR,
    MULTIPLAN_FIELD_CANCEL_ID, MULTIPLAN_FIELD_PREFIX, MULTIPLAN_FIELD_SAVE_ID,
    MULTIPLAN_GROUP_LEAVE_ID, MULTIPLAN_GROUP_NEW_ID, MULTIPLAN_GROUP_REMOVE_ID,
    MULTIPLAN_GROUP_RENAME_ID, MULTIPLAN_NEW_PR_ID, MULTIPLAN_NEW_PR_REPOSITORIES_ID,
    MULTIPLAN_NEW_PR_REPOSITORY_PREFIX, MULTIPLAN_NEW_PR_TITLE_ID, MULTIPLAN_PR_ESTIMATE_PREFIX,
    MULTIPLAN_PR_GROUP_PREFIX, MULTIPLAN_PR_LINK_PREFIX, MULTIPLAN_PR_ORDER_PREFIX,
    MULTIPLAN_PR_REMOVE_PREFIX, MULTIPLAN_PR_RENAME_PREFIX, MULTIPLAN_PR_SIZE_PREFIX,
    MULTIPLAN_PR_UNORDER_PREFIX, MULTIPLAN_RENAME_ID, MULTIPLAN_STEP_ADD_ID,
    MULTIPLAN_STEP_DONE_PREFIX, MULTIPLAN_STEP_DOWN_PREFIX, MULTIPLAN_STEP_REMOVE_PREFIX,
    MULTIPLAN_STEP_RENAME_PREFIX, MULTIPLAN_STEP_UP_PREFIX, MULTIPLAN_UNDO_ID, prefixed_id,
};
use crate::model::{
    GraphKey, MultiplanAction, MultiplanTab, PlanAction, PlanCardView, PlanChoice, PlanField,
    PlanMenu, PlanOpen, repository_name, unorder,
};
use crate::molecules::{
    DropdownAlign, content_layout as layout, dropdown_host, menu_row, option_row, radio_row,
    section_caption, selectable_tab,
};
use crate::theme;

type Act = ActionHandler<MultiplanAction>;

const SIZES: [(MultiplanSize, &str); 3] = [
    (MultiplanSize::S, copy::MULTIPLAN_SIZE_S),
    (MultiplanSize::M, copy::MULTIPLAN_SIZE_M),
    (MultiplanSize::L, copy::MULTIPLAN_SIZE_L),
];

pub(super) struct WaitLinks {
    pub prefix: &'static str,
    pub open: fn(String) -> MultiplanAction,
}

fn plan(on: &Act, action: PlanAction) -> Option<ClickHandler> {
    press(action_click(on, MultiplanAction::Plan(action)))
}

fn idle(tab: &MultiplanTab, on: &Act, action: PlanAction) -> Option<ClickHandler> {
    press_if(!tab.busy(), action_click(on, MultiplanAction::Plan(action)))
}

fn change(tab: &MultiplanTab, on: &Act, edit: MultiplanEdit) -> Option<ClickHandler> {
    idle(tab, on, PlanAction::Apply(vec![edit]))
}

fn labelled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    tab_reachable(button(ButtonKind::Ghost, id.into(), label, on_click))
}

fn small(
    id: SharedString,
    icon: IconName,
    label: &'static str,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    icon_button(id, icon, label, IconButtonKind::Compact, on_click)
}

fn keeps_keys(area: Div) -> Div {
    area.on_key_down(|event, window, cx| {
        let used =
            matches!(GraphKey::of(&event.keystroke), Some(GraphKey::Open | GraphKey::Remove));
        if used && !typing_in_field(window, cx) {
            cx.stop_propagation();
        }
    })
}

fn opened_by(field: &PlanField) -> (SharedString, &'static str) {
    match field {
        PlanField::Programme => (MULTIPLAN_RENAME_ID.into(), copy::MULTIPLAN_NAME_PLACEHOLDER),
        PlanField::Title(pr) => {
            (prefixed_id(MULTIPLAN_PR_RENAME_PREFIX, pr), copy::MULTIPLAN_TITLE_PLACEHOLDER)
        }
        PlanField::Estimate(pr) => {
            (prefixed_id(MULTIPLAN_PR_ESTIMATE_PREFIX, pr), copy::MULTIPLAN_ESTIMATE_PLACEHOLDER)
        }
        PlanField::NewGroup(_) => {
            (MULTIPLAN_GROUP_NEW_ID.into(), copy::MULTIPLAN_GROUP_PLACEHOLDER)
        }
        PlanField::GroupName(_) => {
            (MULTIPLAN_GROUP_RENAME_ID.into(), copy::MULTIPLAN_GROUP_PLACEHOLDER)
        }
        PlanField::NewStep(_) => (MULTIPLAN_STEP_ADD_ID.into(), copy::MULTIPLAN_STEP_PLACEHOLDER),
        PlanField::Step { step, .. } => {
            (prefixed_id(MULTIPLAN_STEP_RENAME_PREFIX, step), copy::MULTIPLAN_STEP_PLACEHOLDER)
        }
    }
}

fn field_or(tab: &MultiplanTab, on: &Act, field: &PlanField, shown: impl FnOnce() -> Div) -> Div {
    if tab.plan.field() != Some(field) {
        return shown();
    }
    let (opener, placeholder) = opened_by(field);
    let input = text_input(
        prefixed_id(MULTIPLAN_FIELD_PREFIX, &opener),
        &tab.plan.text,
        placeholder,
        edit_action(on, |text| MultiplanAction::Plan(PlanAction::Edit(text))),
    )
    .on_enter_action(on, MultiplanAction::Plan(PlanAction::Submit))
    .autofocus(true);
    inline_row()
        .child(layout::flexible().child(input))
        .child(labelled(
            MULTIPLAN_FIELD_SAVE_ID,
            copy::SAVED_SAVE,
            idle(tab, on, PlanAction::Submit),
        ))
        .child(labelled(MULTIPLAN_FIELD_CANCEL_ID, copy::CANCEL, plan(on, PlanAction::Close)))
}

fn opener(
    tab: &MultiplanTab,
    on: &Act,
    field: PlanField,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let (id, _) = opened_by(&field);
    labelled(id, label, idle(tab, on, PlanAction::Open(PlanOpen::Field(field))))
}

fn row(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    tab_reachable(menu_row(id.into(), label, false, on_click))
}

fn choice_rows(tab: &MultiplanTab, on: &Act, choices: &[PlanChoice]) -> Vec<Stateful<Div>> {
    let pick = |(index, choice): (usize, &PlanChoice)| {
        row(
            prefixed_id(MULTIPLAN_CHOICE_PREFIX, &index.to_string()),
            choice.label.clone(),
            idle(tab, on, PlanAction::Pick(choice.edits.clone())),
        )
    };
    choices.iter().enumerate().map(pick).collect()
}

fn or_note(rows: Vec<Stateful<Div>>, note: &'static str) -> Vec<Stateful<Div>> {
    if rows.is_empty() { vec![menu_row(MULTIPLAN_CHOICE_PREFIX, note, false, None)] } else { rows }
}

fn menu(
    tab: &MultiplanTab,
    on: &Act,
    menu: PlanMenu,
    (id, label): (SharedString, SharedString),
    rows: impl FnOnce() -> Vec<Stateful<Div>>,
) -> Div {
    let panel = tab.plan.shows(&menu).then(|| {
        layout::column(layout::COMPACT)
            .max_h(px(theme::MULTIPLAN_NEARBY_MAX_HEIGHT_PX))
            .scroll_y(MULTIPLAN_CHOICES_ID)
            .children(rows())
            .into_any_element()
    });
    let dismiss = Rc::clone(on);
    dropdown_host(
        id.clone(),
        labelled(id, label, idle(tab, on, PlanAction::Open(PlanOpen::Menu(menu)))),
        panel,
        theme::MULTIPLAN_QUEUE_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(MultiplanAction::Plan(PlanAction::Close), cx),
    )
}

fn group_rows(tab: &MultiplanTab, card: &PlanCardView, on: &Act) -> Vec<Stateful<Div>> {
    let join = |label: Option<String>| MultiplanEdit::SetGroup { pr: card.id.clone(), label };
    let choices: Vec<PlanChoice> = card
        .groups
        .iter()
        .map(|label| PlanChoice { label: label.clone(), edits: vec![join(Some(label.clone()))] })
        .collect();
    let mut rows = choice_rows(tab, on, &choices);
    let field = |id: &'static str, label: &'static str, field: PlanField| {
        row(id, label, idle(tab, on, PlanAction::Open(PlanOpen::Field(field))))
    };
    rows.push(field(
        MULTIPLAN_GROUP_NEW_ID,
        copy::MULTIPLAN_GROUP_NEW,
        PlanField::NewGroup(card.id.clone()),
    ));
    if let Some((group, _)) = &card.group {
        rows.push(field(
            MULTIPLAN_GROUP_RENAME_ID,
            copy::MULTIPLAN_GROUP_RENAME,
            PlanField::GroupName(group.clone()),
        ));
        rows.push(row(
            MULTIPLAN_GROUP_LEAVE_ID,
            copy::MULTIPLAN_GROUP_LEAVE,
            idle(tab, on, PlanAction::Pick(vec![join(None)])),
        ));
        rows.push(row(
            MULTIPLAN_GROUP_REMOVE_ID,
            copy::MULTIPLAN_GROUP_REMOVE,
            idle(
                tab,
                on,
                PlanAction::Pick(vec![MultiplanEdit::RemoveGroup { group: group.clone() }]),
            ),
        ));
    }
    rows
}

fn group_row(tab: &MultiplanTab, card: &PlanCardView, on: &Act) -> Div {
    let shown = || {
        let label: SharedString = card
            .group
            .as_ref()
            .map_or_else(|| copy::MULTIPLAN_GROUP_NONE.into(), |(_, label)| label.clone().into());
        option_row(
            copy::MULTIPLAN_GROUP,
            menu(
                tab,
                on,
                PlanMenu::Group(card.id.clone()),
                (prefixed_id(MULTIPLAN_PR_GROUP_PREFIX, &card.id), label),
                || group_rows(tab, card, on),
            ),
        )
    };
    field_or(tab, on, &PlanField::NewGroup(card.id.clone()), || match &card.group {
        Some((group, _)) => field_or(tab, on, &PlanField::GroupName(group.clone()), shown),
        None => shown(),
    })
}

fn size_row(tab: &MultiplanTab, card: &PlanCardView, on: &Act) -> Div {
    let estimate = PlanField::Estimate(card.id.clone());
    field_or(tab, on, &estimate, || {
        let label = card
            .estimate
            .map_or_else(|| copy::MULTIPLAN_ESTIMATE_ADD.to_owned(), copy::multiplan_estimate);
        let sizes = SIZES.map(|(size, label)| {
            let edit = MultiplanEdit::SetSize { pr: card.id.clone(), size };
            tab_reachable(selectable_tab(
                prefixed_id(MULTIPLAN_PR_SIZE_PREFIX, label),
                label,
                card.size == size,
                action_click(on, MultiplanAction::Plan(PlanAction::Apply(vec![edit]))),
            ))
        });
        option_row(
            copy::MULTIPLAN_SIZE,
            inline_row().children(sizes).child(opener(tab, on, estimate.clone(), label)),
        )
    })
}

fn order_rows(tab: &MultiplanTab, card: &PlanCardView, links: &WaitLinks, on: &Act) -> Div {
    let waits = card.after.iter().map(|(id, key)| {
        inline_row()
            .gap_0()
            .child(labelled(
                prefixed_id(links.prefix, id),
                key.clone(),
                press(action_click(on, (links.open)(id.clone()))),
            ))
            .child(small(
                prefixed_id(MULTIPLAN_PR_UNORDER_PREFIX, id),
                IconName::X,
                copy::MULTIPLAN_ORDER_REMOVE,
                change(tab, on, unorder(id, &card.id)),
            ))
    });
    let add = menu(
        tab,
        on,
        PlanMenu::Order(card.id.clone()),
        (prefixed_id(MULTIPLAN_PR_ORDER_PREFIX, &card.id), copy::MULTIPLAN_ORDER_ADD.into()),
        || or_note(choice_rows(tab, on, &card.can_follow), copy::MULTIPLAN_ORDER_EMPTY),
    );
    layout::column(layout::COMPACT)
        .child(section_caption(copy::MULTIPLAN_FOCUS_WAITS_ON, Some(card.after.len())))
        .child(inline_row().flex_wrap().children(waits).child(add))
}

fn card_actions(tab: &MultiplanTab, card: &PlanCardView, on: &Act) -> Div {
    let title = PlanField::Title(card.id.clone());
    field_or(tab, on, &title, || {
        inline_row()
            .flex_wrap()
            .child(opener(tab, on, title.clone(), copy::MULTIPLAN_RENAME_PR))
            .children(card.planned.then(|| {
                menu(
                    tab,
                    on,
                    PlanMenu::Link(card.id.clone()),
                    (
                        prefixed_id(MULTIPLAN_PR_LINK_PREFIX, &card.id),
                        copy::MULTIPLAN_LINK_PR.into(),
                    ),
                    || or_note(choice_rows(tab, on, &card.can_link), copy::MULTIPLAN_LINK_EMPTY),
                )
            }))
            .child(labelled(
                prefixed_id(MULTIPLAN_PR_REMOVE_PREFIX, &card.id),
                copy::MULTIPLAN_REMOVE_PR,
                change(tab, on, MultiplanEdit::RemovePr { pr: card.id.clone() })
                    .filter(|_| !card.building),
            ))
    })
}

pub(super) fn card_editor(
    tab: &MultiplanTab,
    card: &PlanCardView,
    links: &WaitLinks,
    on: &Act,
) -> Stateful<Div> {
    keeps_keys(layout::column(layout::NORMAL))
        .id(prefixed_id(MULTIPLAN_EDITOR_SELECTOR, &card.id))
        .debug_selector(|| MULTIPLAN_EDITOR_SELECTOR.to_owned())
        .child(group_row(tab, card, on))
        .child(size_row(tab, card, on))
        .child(order_rows(tab, card, links, on))
        .child(card_actions(tab, card, on))
}

pub(super) fn step_editor(tab: &MultiplanTab, card: &PlanCardView, on: &Act) -> Div {
    let last = card.steps.len().saturating_sub(1);
    let steps = card.steps.iter().enumerate().map(|(index, step)| {
        let (pr, step_id) = (card.id.clone(), step.id.clone());
        let field = PlanField::Step { pr: pr.clone(), step: step_id.clone() };
        let to = |position: usize| MultiplanEdit::MoveStep {
            pr: pr.clone(),
            step_id: step_id.clone(),
            position,
        };
        let removed = MultiplanEdit::Patch(MultiplanPatchOp::RemoveStep {
            pr_key: pr.clone(),
            step_id: step_id.clone(),
        });
        let done = MultiplanEdit::SetStepDone {
            pr: pr.clone(),
            step_id: step_id.clone(),
            done: !step.done,
        };
        let shown = || {
            inline_row()
                .child(tab_reachable(toggle(
                    prefixed_id(MULTIPLAN_STEP_DONE_PREFIX, &step.id),
                    step.done,
                    change(tab, on, done),
                )))
                .child(
                    layout::flexible()
                        .text_size(px(theme::TYPE_ROW_SECONDARY_PX))
                        .child(step.label.clone()),
                )
                .child(small(
                    prefixed_id(MULTIPLAN_STEP_RENAME_PREFIX, &step.id),
                    IconName::Pencil,
                    copy::MULTIPLAN_STEP_RENAME,
                    idle(tab, on, PlanAction::Open(PlanOpen::Field(field.clone()))),
                ))
                .child(small(
                    prefixed_id(MULTIPLAN_STEP_UP_PREFIX, &step.id),
                    IconName::ChevronUp,
                    copy::MULTIPLAN_STEP_UP,
                    index.checked_sub(1).and_then(|above| change(tab, on, to(above))),
                ))
                .child(small(
                    prefixed_id(MULTIPLAN_STEP_DOWN_PREFIX, &step.id),
                    IconName::ChevronDown,
                    copy::MULTIPLAN_STEP_DOWN,
                    change(tab, on, to(index + 1)).filter(|_| index < last),
                ))
                .child(small(
                    prefixed_id(MULTIPLAN_STEP_REMOVE_PREFIX, &step.id),
                    IconName::Trash,
                    copy::MULTIPLAN_STEP_REMOVE,
                    change(tab, on, removed),
                ))
        };
        layout::column(layout::COMPACT)
            .child(field_or(tab, on, &field, shown))
            .children(step.evidence.clone().map(muted_text))
    });
    let new = PlanField::NewStep(card.id.clone());
    keeps_keys(layout::column(layout::NORMAL))
        .child(section_title(copy::MULTIPLAN_STEPS))
        .children(steps)
        .child(field_or(tab, on, &new, || {
            inline_row().child(opener(tab, on, new.clone(), copy::MULTIPLAN_STEP_ADD))
        }))
}

pub(super) fn programme_editor(tab: &MultiplanTab, on: &Act) -> Div {
    field_or(tab, on, &PlanField::Programme, || {
        keeps_keys(inline_row())
            .child(small(
                MULTIPLAN_RENAME_ID.into(),
                IconName::Pencil,
                copy::MULTIPLAN_RENAME_PROGRAMME,
                idle(tab, on, PlanAction::Open(PlanOpen::Field(PlanField::Programme))),
            ))
            .child(small(
                MULTIPLAN_UNDO_ID.into(),
                IconName::Undo2,
                copy::MULTIPLAN_UNDO_ACTION,
                idle(tab, on, PlanAction::Undo).filter(|_| tab.plan.edited.is_some()),
            ))
    })
    .when(tab.plan.field() == Some(&PlanField::Programme), |row| {
        row.w(px(theme::MULTIPLAN_POPOVER_WIDTH_PX))
    })
}

pub(super) fn new_pr_form(tab: &MultiplanTab, on: &Act) -> Div {
    let draft = &tab.plan;
    let ready = !tab.busy() && !draft.title.trim().is_empty() && draft.repository.is_some();
    let submit = MultiplanAction::Plan(PlanAction::PlanPr);
    layout::column(layout::NORMAL)
        .child(section_title(copy::MULTIPLAN_NEW_PR))
        .child(meta_text(copy::MULTIPLAN_NEW_PR_DETAIL))
        .child(
            text_input(
                MULTIPLAN_NEW_PR_TITLE_ID,
                &draft.title,
                copy::MULTIPLAN_TITLE_PLACEHOLDER,
                edit_action(on, |text| MultiplanAction::Plan(PlanAction::NewTitle(text))),
            )
            .on_enter_action(on, submit.clone()),
        )
        .children(
            draft
                .repositories
                .is_empty()
                .then(|| muted_text(copy::MULTIPLAN_STACK_NO_REPOSITORIES)),
        )
        .child(
            layout::column(layout::COMPACT)
                .max_h(px(theme::MULTIPLAN_REPOSITORIES_MAX_HEIGHT_PX))
                .scroll_y(MULTIPLAN_NEW_PR_REPOSITORIES_ID)
                .children(draft.repositories.iter().map(|path| {
                    let name = repository_name(Path::new(path))
                        .map_or_else(|| path.clone(), str::to_owned);
                    let pick = MultiplanAction::Plan(PlanAction::NewRepository(path.clone()));
                    tab_reachable(radio_row(
                        prefixed_id(MULTIPLAN_NEW_PR_REPOSITORY_PREFIX, path),
                        name,
                        Some(path.clone().into()),
                        draft.repository.as_ref() == Some(path),
                        Box::new(action_click(on, pick)),
                    ))
                })),
        )
        .child(tab_reachable(button(
            ButtonKind::Secondary,
            MULTIPLAN_NEW_PR_ID,
            copy::MULTIPLAN_NEW_PR,
            press_if(ready, action_click(on, submit)),
        )))
}

use std::path::Path;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, px};
use shared_types::multiplan::{MultiplanEdit, MultiplanPatchOp, MultiplanSize};

use crate::atoms::{
    ActionHandler, ButtonKind, ClickHandler, IconButtonKind, IconName, ScrollRegion, action_click,
    button, edit_action, icon_button, inline_row, meta_text, muted_text, press, press_if,
    section_title, tab_reachable, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_CHOICES_ID, MULTIPLAN_EDITOR_SELECTOR, MULTIPLAN_FIELD_CANCEL_ID,
    MULTIPLAN_FIELD_PREFIX, MULTIPLAN_FIELD_SAVE_ID, MULTIPLAN_GROUP_NEW_ID,
    MULTIPLAN_GROUP_RENAME_ID, MULTIPLAN_NEW_PR_ID, MULTIPLAN_NEW_PR_TITLE_ID,
    MULTIPLAN_PR_ESTIMATE_PREFIX, MULTIPLAN_PR_GROUP_PREFIX, MULTIPLAN_PR_LINK_PREFIX,
    MULTIPLAN_PR_ORDER_PREFIX, MULTIPLAN_PR_REMOVE_PREFIX, MULTIPLAN_PR_RENAME_PREFIX,
    MULTIPLAN_PR_SIZE_PREFIX, MULTIPLAN_PR_UNORDER_PREFIX, MULTIPLAN_RENAME_ID,
    MULTIPLAN_REPOSITORIES_ID, MULTIPLAN_REPOSITORY_PREFIX, MULTIPLAN_STEP_ADD_ID,
    MULTIPLAN_STEP_DONE_PREFIX, MULTIPLAN_STEP_DOWN_PREFIX, MULTIPLAN_STEP_REMOVE_PREFIX,
    MULTIPLAN_STEP_RENAME_PREFIX, MULTIPLAN_STEP_UP_PREFIX, MULTIPLAN_UNDO_ID, prefixed_id,
};
use crate::model::{
    MultiplanAction, MultiplanTab, PlanAction, PlanCardView, PlanChoice, PlanField, PlanMenu,
    PlanOpen, RepositoryPick, repository_name, unorder,
};
use crate::molecules::{
    DropdownAlign, choice_list, content_layout as layout, dropdown_host, open_on_arrows,
    option_row, radio_row, section_caption, selectable_tab,
};
use crate::theme;

type Act = ActionHandler<MultiplanAction>;

const SIZES: [(MultiplanSize, ::texts::Text); 3] = [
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
    label: impl Into<Caption>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let label: Caption = label.into();
    icon_button(id, icon, label, IconButtonKind::Compact, on_click)
}

fn opened_by(field: &PlanField) -> (SharedString, &'static str) {
    match field {
        PlanField::Programme => {
            (MULTIPLAN_RENAME_ID.into(), copy::MULTIPLAN_NAME_PLACEHOLDER.as_str())
        }
        PlanField::Title(pr) => (
            prefixed_id(MULTIPLAN_PR_RENAME_PREFIX, pr),
            copy::MULTIPLAN_TITLE_PLACEHOLDER.as_str(),
        ),
        PlanField::Estimate(pr) => (
            prefixed_id(MULTIPLAN_PR_ESTIMATE_PREFIX, pr),
            copy::MULTIPLAN_ESTIMATE_PLACEHOLDER.as_str(),
        ),
        PlanField::NewGroup(_) => {
            (MULTIPLAN_GROUP_NEW_ID.into(), copy::MULTIPLAN_GROUP_PLACEHOLDER.as_str())
        }
        PlanField::GroupName(_) => {
            (MULTIPLAN_GROUP_RENAME_ID.into(), copy::MULTIPLAN_GROUP_PLACEHOLDER.as_str())
        }
        PlanField::NewStep(_) => {
            (MULTIPLAN_STEP_ADD_ID.into(), copy::MULTIPLAN_STEP_PLACEHOLDER.as_str())
        }
        PlanField::Step { step, .. } => (
            prefixed_id(MULTIPLAN_STEP_RENAME_PREFIX, step),
            copy::MULTIPLAN_STEP_PLACEHOLDER.as_str(),
        ),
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
        .child(labelled(
            MULTIPLAN_FIELD_CANCEL_ID,
            copy::CANCEL.as_str(),
            plan(on, PlanAction::Close),
        ))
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

fn picks(choices: Vec<PlanChoice>) -> Vec<(SharedString, MultiplanAction)> {
    choices
        .into_iter()
        .map(|PlanChoice { label, edits }| {
            (label.into(), MultiplanAction::Plan(PlanAction::Pick(edits)))
        })
        .collect()
}

fn menu(
    tab: &MultiplanTab,
    on: &Act,
    menu: PlanMenu,
    (id, label): (SharedString, SharedString),
    rows: impl FnOnce() -> Vec<(SharedString, MultiplanAction)>,
) -> Div {
    let empty = match &menu {
        PlanMenu::Group(_) => copy::MULTIPLAN_GROUP_NONE.as_str(),
        PlanMenu::Order(_) => copy::MULTIPLAN_ORDER_EMPTY.as_str(),
        PlanMenu::Link(_) => copy::MULTIPLAN_LINK_EMPTY.as_str(),
    };
    let open = tab.plan.shows(&menu);
    let opener = idle(tab, on, PlanAction::Open(PlanOpen::Menu(menu.clone())));
    let trigger =
        labelled(id.clone(), label, idle(tab, on, PlanAction::Open(PlanOpen::Menu(menu))))
            .when_some(opener, |trigger, opener| open_on_arrows(trigger, open, opener));
    let panel = open.then(|| match rows() {
        rows if rows.is_empty() => muted_text(empty).into_any_element(),
        rows => choice_list(MULTIPLAN_CHOICES_ID, rows, on),
    });
    let dismiss = Rc::clone(on);
    dropdown_host(
        id.clone(),
        trigger,
        panel,
        theme::MULTIPLAN_QUEUE_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(MultiplanAction::Plan(PlanAction::Close), cx),
    )
}

fn group_rows(card: &PlanCardView) -> Vec<(SharedString, MultiplanAction)> {
    let join = |label: Option<String>| MultiplanEdit::SetGroup { pr: card.id.clone(), label };
    let pick = |edit| MultiplanAction::Plan(PlanAction::Pick(vec![edit]));
    let field = |field| MultiplanAction::Plan(PlanAction::Open(PlanOpen::Field(field)));
    let mut rows: Vec<(SharedString, MultiplanAction)> = card
        .groups
        .iter()
        .map(|label| (label.clone().into(), pick(join(Some(label.clone())))))
        .collect();
    rows.push((copy::MULTIPLAN_GROUP_NEW.into(), field(PlanField::NewGroup(card.id.clone()))));
    if let Some((group, _)) = &card.group {
        rows.extend([
            (copy::MULTIPLAN_GROUP_RENAME.into(), field(PlanField::GroupName(group.clone()))),
            (copy::MULTIPLAN_GROUP_LEAVE.into(), pick(join(None))),
            (
                copy::MULTIPLAN_GROUP_REMOVE.into(),
                pick(MultiplanEdit::RemoveGroup { group: group.clone() }),
            ),
        ]);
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
                || group_rows(card),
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
                prefixed_id(MULTIPLAN_PR_SIZE_PREFIX, label.as_str()),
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
                copy::MULTIPLAN_ORDER_REMOVE.as_str(),
                change(tab, on, unorder(id, &card.id)),
            ))
    });
    let add = menu(
        tab,
        on,
        PlanMenu::Order(card.id.clone()),
        (prefixed_id(MULTIPLAN_PR_ORDER_PREFIX, &card.id), copy::MULTIPLAN_ORDER_ADD.into()),
        || picks(tab.order_choices(&card.id)),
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
                    || picks(tab.link_choices(&card.id)),
                )
            }))
            .child(labelled(
                prefixed_id(MULTIPLAN_PR_REMOVE_PREFIX, &card.id),
                copy::MULTIPLAN_REMOVE_PR.as_str(),
                change(tab, on, MultiplanEdit::RemovePr { pr: card.id.clone() }),
            ))
    })
}

pub(super) fn card_editor(
    tab: &MultiplanTab,
    card: &PlanCardView,
    links: &WaitLinks,
    on: &Act,
) -> Stateful<Div> {
    layout::column(layout::NORMAL)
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
                        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
                        .child(step.label.clone()),
                )
                .child(small(
                    prefixed_id(MULTIPLAN_STEP_RENAME_PREFIX, &step.id),
                    IconName::Pencil,
                    copy::MULTIPLAN_STEP_RENAME.as_str(),
                    idle(tab, on, PlanAction::Open(PlanOpen::Field(field.clone()))),
                ))
                .child(small(
                    prefixed_id(MULTIPLAN_STEP_UP_PREFIX, &step.id),
                    IconName::ChevronUp,
                    copy::MULTIPLAN_STEP_UP.as_str(),
                    index.checked_sub(1).and_then(|above| change(tab, on, to(above))),
                ))
                .child(small(
                    prefixed_id(MULTIPLAN_STEP_DOWN_PREFIX, &step.id),
                    IconName::ChevronDown,
                    copy::MULTIPLAN_STEP_DOWN.as_str(),
                    change(tab, on, to(index + 1)).filter(|_| index < last),
                ))
                .child(small(
                    prefixed_id(MULTIPLAN_STEP_REMOVE_PREFIX, &step.id),
                    IconName::Trash,
                    copy::MULTIPLAN_STEP_REMOVE.as_str(),
                    change(tab, on, removed),
                ))
        };
        layout::column(layout::COMPACT)
            .child(field_or(tab, on, &field, shown))
            .children(step.evidence.clone().map(muted_text))
    });
    let new = PlanField::NewStep(card.id.clone());
    layout::column(layout::NORMAL)
        .child(section_title(copy::MULTIPLAN_STEPS))
        .children(steps)
        .child(field_or(tab, on, &new, || {
            inline_row().child(opener(tab, on, new.clone(), copy::MULTIPLAN_STEP_ADD))
        }))
}

pub(super) fn programme_editor(tab: &MultiplanTab, on: &Act) -> Div {
    field_or(tab, on, &PlanField::Programme, || {
        inline_row()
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

pub(super) fn repository_chooser(
    pick: &RepositoryPick,
    choose: fn(String) -> MultiplanAction,
    on: &Act,
) -> Div {
    let rows = pick.paths.iter().map(|path| {
        let name = repository_name(Path::new(path)).map_or_else(|| path.clone(), str::to_owned);
        tab_reachable(radio_row(
            prefixed_id(MULTIPLAN_REPOSITORY_PREFIX, path),
            name,
            Some(path.clone().into()),
            pick.chosen.as_ref() == Some(path),
            Box::new(action_click(on, choose(path.clone()))),
        ))
    });
    layout::column(layout::COMPACT)
        .children(pick.paths.is_empty().then(|| muted_text(copy::MULTIPLAN_STACK_NO_REPOSITORIES)))
        .child(
            layout::column(layout::COMPACT)
                .max_h(px(theme::MULTIPLAN_REPOSITORIES_MAX_HEIGHT_PX))
                .scroll_y(MULTIPLAN_REPOSITORIES_ID)
                .children(rows),
        )
}

pub(super) fn new_pr_form(tab: &MultiplanTab, on: &Act) -> Div {
    let draft = &tab.plan;
    let ready = !tab.busy() && !draft.title.trim().is_empty() && draft.repository.chosen.is_some();
    let submit = MultiplanAction::Plan(PlanAction::PlanPr);
    layout::column(layout::NORMAL)
        .child(section_title(copy::MULTIPLAN_NEW_PR))
        .child(meta_text(copy::MULTIPLAN_NEW_PR_DETAIL))
        .child(
            text_input(
                MULTIPLAN_NEW_PR_TITLE_ID,
                &draft.title,
                copy::MULTIPLAN_TITLE_PLACEHOLDER.as_str(),
                edit_action(on, |text| MultiplanAction::Plan(PlanAction::NewTitle(text))),
            )
            .on_enter_action(on, submit.clone()),
        )
        .child(repository_chooser(
            &draft.repository,
            |path| MultiplanAction::Plan(PlanAction::NewRepository(path)),
            on,
        ))
        .child(tab_reachable(button(
            ButtonKind::Secondary,
            MULTIPLAN_NEW_PR_ID,
            copy::MULTIPLAN_NEW_PR,
            press_if(ready, action_click(on, submit)),
        )))
}

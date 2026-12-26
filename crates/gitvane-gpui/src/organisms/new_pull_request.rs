use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, FocusHandle, ScrollHandle, SharedString, div, px};

use super::modal_overlay::{ModalSections, ModalShell, modal_bar, modal_shell};
use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, ScrollRegion, action_click,
    action_press_if, button, edit_action, icon_button, muted_text, offline_markdown, press_if,
    section_title, steady_scrollbar_frame, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    NEW_PR_BASE_ID, NEW_PR_BODY_ID, NEW_PR_CANCEL_ID, NEW_PR_CREATE_ID, NEW_PR_DRAFT_ID,
    NEW_PR_FORM_SELECTOR, NEW_PR_LABEL_CHIPS_ID, NEW_PR_LABEL_REMOVE_PREFIX,
    NEW_PR_LABEL_SUGGESTIONS_ID, NEW_PR_LABELS_ID, NEW_PR_OPEN_EXISTING_ID, NEW_PR_PEOPLE_ID,
    NEW_PR_PREVIEW_ID, NEW_PR_PREVIEW_SCROLL_ID, NEW_PR_PUSH_ID, NEW_PR_REVIEWER_CHIPS_ID,
    NEW_PR_REVIEWER_REMOVE_PREFIX, NEW_PR_REVIEWER_SUGGESTIONS_ID, NEW_PR_REVIEWERS_ID,
    NEW_PR_SCROLL_ID, NEW_PR_TARGET_ID, NEW_PR_TEMPLATE_ID, NEW_PR_TITLE_ID,
    PR_TEXT_TAKE_SERVER_ID, new_pr_label_suggestion_id, new_pr_reviewer_suggestion_id, verdict_id,
};
use gitvane_core::new_pull_request::{HeadState, PullRequestOffer};

use crate::model::{
    NewPullRequestAction, NewPullRequestForm, PullRequestTextAction, PullRequestTextForm,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{
    PickerChoice, PickerField, SelectState, labeled_input, picker_input, select_row,
};
use crate::theme;

pub fn new_pull_request_modal(
    form: &NewPullRequestForm,
    focus: &FocusHandle,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<NewPullRequestAction>,
) -> Option<AnyElement> {
    let offer = form.shown()?;
    let idle = !form.busy();
    let target = select_row(
        NEW_PR_TARGET_ID,
        copy::NEW_PR_TARGET_FIELD,
        SharedString::from(offer.repository.full_path.clone()),
        SelectState { open: form.target_menu(), enabled: idle && offer.targets.len() > 1 },
        NewPullRequestAction::SetTargetMenu,
        offer
            .targets
            .iter()
            .map(|full_path| {
                let pick = NewPullRequestAction::Target(full_path.clone());
                (SharedString::from(full_path.clone()), pick)
            })
            .collect(),
        on_action,
    );
    let already_open = form
        .already_open()
        .map(|(number, _)| muted_text(copy::pull_request_already_open(number)).truncate());
    let base = select_row(
        NEW_PR_BASE_ID,
        copy::NEW_PR_BASE_FIELD,
        SharedString::from(offer.base_branch.clone()),
        SelectState { open: form.base_menu(), enabled: idle && !offer.bases.is_empty() },
        NewPullRequestAction::SetBaseMenu,
        offer
            .bases
            .iter()
            .map(|base| {
                (SharedString::from(base.clone()), NewPullRequestAction::Base(base.clone()))
            })
            .collect(),
        on_action,
    );
    let template = (!offer.templates.is_empty()).then(|| {
        let default = SharedString::from(copy::NEW_PR_TEMPLATE_DEFAULT);
        let picked = form.template().cloned().map_or(default.clone(), SharedString::from);
        let choices = std::iter::once((default, NewPullRequestAction::Template(None)))
            .chain(offer.templates.iter().map(|found| {
                let pick = NewPullRequestAction::Template(Some(found.name.clone()));
                (SharedString::from(found.name.clone()), pick)
            }))
            .collect();
        select_row(
            NEW_PR_TEMPLATE_ID,
            copy::NEW_PR_TEMPLATE_FIELD,
            picked,
            SelectState { open: form.template_menu(), enabled: idle && !form.typed_body() },
            NewPullRequestAction::SetTemplateMenu,
            choices,
            on_action,
        )
    });
    let title = labeled_input(
        copy::NEW_PR_TITLE_FIELD,
        text_input(
            NEW_PR_TITLE_ID,
            form.title(),
            copy::NEW_PR_TITLE_PLACEHOLDER,
            edit_action(on_action, NewPullRequestAction::Title),
        )
        .autofocus(true),
    );
    let borrowed_names = offer
        .borrowed_from
        .as_deref()
        .map(|source| muted_text(copy::base_names_from(&offer.repository.full_path, source)));
    let fields = layout::column(layout::NORMAL)
        .children(already_open)
        .child(
            layout::row(layout::NORMAL)
                .items_start()
                .child(layout::flexible().child(target))
                .child(layout::flexible().child(base)),
        )
        .children(borrowed_names)
        .child(title)
        .children(template)
        .child(description(
            (form.body(), form.preview()),
            NewPullRequestAction::Body,
            NewPullRequestAction::TogglePreview,
            on_action,
        ))
        .child(people(offer, form, on_action).debug_selector(|| NEW_PR_PEOPLE_ID.to_owned()));
    let publish = match offer.head_state {
        HeadState::Published => None,
        HeadState::Ahead => Some(copy::NEW_PR_PUSH),
        HeadState::Diverged => Some(copy::NEW_PR_OPEN_PUSH),
    };
    let draft = layout::inline(layout::NORMAL)
        .mr_auto()
        .child(toggle(
            NEW_PR_DRAFT_ID,
            form.draft(),
            press_if(idle, action_click(on_action, NewPullRequestAction::ToggleDraft)),
        ))
        .child(muted_text(copy::NEW_PR_DRAFT));
    let footer = modal_bar()
        .justify_end()
        .child(draft)
        .child(button(
            ButtonKind::Secondary,
            NEW_PR_CANCEL_ID,
            copy::CANCEL,
            press_if(idle, action_click(on_action, NewPullRequestAction::Cancel)),
        ))
        .children(publish.map(|label| {
            button(
                ButtonKind::Secondary,
                NEW_PR_PUSH_ID,
                label,
                press_if(idle, action_click(on_action, NewPullRequestAction::Push)),
            )
        }))
        .child(match form.already_open() {
            Some(_) => button(
                ButtonKind::Primary,
                NEW_PR_OPEN_EXISTING_ID,
                copy::NEW_PR_OPEN_EXISTING,
                press_if(true, action_click(on_action, NewPullRequestAction::OpenExisting)),
            ),
            None => button(
                ButtonKind::Primary,
                NEW_PR_CREATE_ID,
                copy::NEW_PR_CREATE,
                press_if(form.can_create(), action_click(on_action, NewPullRequestAction::Create)),
            ),
        });
    let source = match &offer.fork {
        Some(fork) => format!("{}:{}", fork.full_path, offer.head_branch),
        None => offer.head_branch.clone(),
    };
    let header = modal_bar()
        .child(section_title(copy::NEW_PR_TITLE))
        .child(layout::flexible().truncate().child(muted_text(copy::pull_request_source(&source))));
    let escape = Rc::clone(on_action);
    Some(form_modal((focus, scroll), header, fields, footer, move |cx| {
        escape(NewPullRequestAction::Escape, cx)
    }))
}

fn people(
    offer: &PullRequestOffer,
    form: &NewPullRequestForm,
    on_action: &ActionHandler<NewPullRequestAction>,
) -> Div {
    if !offer.repository.can_write {
        return muted_text(copy::pull_request_people_need_write(&offer.repository.full_path));
    }
    let no_labels = |why: &'static str| labeled_input(copy::NEW_PR_LABELS_FIELD, muted_text(why));
    let labels = match &offer.labels {
        Ok(found) if found.is_empty() => no_labels(copy::NEW_PR_NO_LABELS),
        Ok(_) => labels(form, on_action),
        Err(_) => no_labels(copy::NEW_PR_LABELS_UNAVAILABLE),
    };
    layout::row(layout::NORMAL)
        .items_start()
        .child(layout::flexible().child(reviewers(form, on_action)))
        .child(layout::flexible().child(labels))
}

fn reviewers(form: &NewPullRequestForm, on_action: &ActionHandler<NewPullRequestAction>) -> Div {
    let choices = form
        .reviewer_suggestions()
        .map(|candidate| PickerChoice {
            name: candidate.login.clone(),
            detail: candidate.name.clone(),
            pick: NewPullRequestAction::PickReviewer(candidate.login.clone()),
        })
        .collect();
    let picker = picker_input(
        PickerField {
            id: NEW_PR_REVIEWERS_ID,
            suggestions_id: NEW_PR_REVIEWER_SUGGESTIONS_ID,
            suggestion_id: new_pr_reviewer_suggestion_id,
            draft: form.reviewer_draft(),
            placeholder: copy::PR_REVIEWER_PLACEHOLDER,
        },
        choices,
        NewPullRequestAction::EditReviewer,
        NewPullRequestAction::AddReviewer,
        NewPullRequestAction::DismissReviewers,
        on_action,
    );
    chosen(
        (copy::NEW_PR_REVIEWERS_FIELD, NEW_PR_REVIEWER_REMOVE_PREFIX, NEW_PR_REVIEWER_CHIPS_ID),
        form.reviewers(),
        form.reviewer_unmatched().then_some(copy::NEW_PR_NO_REVIEWER_MATCH),
        NewPullRequestAction::RemoveReviewer,
        on_action,
    )
    .child(picker)
}

fn labels(form: &NewPullRequestForm, on_action: &ActionHandler<NewPullRequestAction>) -> Div {
    let choices = form
        .label_suggestions()
        .map(|label| PickerChoice {
            name: label.clone(),
            detail: None,
            pick: NewPullRequestAction::PickLabel(label.clone()),
        })
        .collect();
    let picker = picker_input(
        PickerField {
            id: NEW_PR_LABELS_ID,
            suggestions_id: NEW_PR_LABEL_SUGGESTIONS_ID,
            suggestion_id: new_pr_label_suggestion_id,
            draft: form.label_draft(),
            placeholder: copy::PR_LABEL_PLACEHOLDER,
        },
        choices,
        NewPullRequestAction::EditLabel,
        NewPullRequestAction::AddLabel,
        NewPullRequestAction::DismissLabels,
        on_action,
    );
    chosen(
        (copy::NEW_PR_LABELS_FIELD, NEW_PR_LABEL_REMOVE_PREFIX, NEW_PR_LABEL_CHIPS_ID),
        form.labels(),
        None,
        NewPullRequestAction::RemoveLabel,
        on_action,
    )
    .child(picker)
}

fn chosen(
    (title, remove_prefix, chips_id): (&'static str, &'static str, &'static str),
    names: &[String],
    note: Option<&'static str>,
    remove: fn(String) -> NewPullRequestAction,
    on_action: &ActionHandler<NewPullRequestAction>,
) -> Div {
    let chips = layout::wrap(layout::NORMAL)
        .children(names.iter().map(|name| {
            layout::inline(layout::COMPACT)
                .child(
                    muted_text(name.clone()).max_w(px(theme::NEW_PR_CHIP_NAME_WIDTH_PX)).truncate(),
                )
                .child(icon_button(
                    verdict_id(remove_prefix, name),
                    IconName::Minus,
                    copy::NEW_PR_REMOVE,
                    IconButtonKind::Compact,
                    action_press_if(true, on_action, remove(name.clone())),
                ))
        }))
        .children(note.map(muted_text));
    layout::column(layout::COMPACT).child(
        layout::inline(layout::NORMAL)
            .h(px(theme::sized(theme::CONTROL_H_SM_PX)))
            .child(section_title(title))
            .child(layout::flexible().h_full().child(chips).scroll_y(chips_id)),
    )
}

pub fn pull_request_text_modal(
    form: &PullRequestTextForm,
    focus: &FocusHandle,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<PullRequestTextAction>,
) -> Option<AnyElement> {
    let (title, body) = form.shown()?;
    let idle = !form.busy();
    let changed = form.changed_on_server();
    let title = labeled_input(
        copy::NEW_PR_TITLE_FIELD,
        text_input(
            NEW_PR_TITLE_ID,
            title,
            copy::NEW_PR_TITLE_PLACEHOLDER,
            edit_action(on_action, PullRequestTextAction::Title),
        )
        .autofocus(true),
    );
    let fields = layout::column(layout::NORMAL)
        .child(title)
        .child(description(
            (body, form.preview()),
            PullRequestTextAction::Body,
            PullRequestTextAction::TogglePreview,
            on_action,
        ))
        .children(changed.then(|| muted_text(copy::PR_TEXT_CHANGED_QUESTION)));
    let footer = modal_bar()
        .justify_end()
        .child(button(
            ButtonKind::Secondary,
            NEW_PR_CANCEL_ID,
            copy::CANCEL,
            press_if(idle, action_click(on_action, PullRequestTextAction::Cancel)),
        ))
        .children(changed.then(|| {
            button(
                ButtonKind::Secondary,
                PR_TEXT_TAKE_SERVER_ID,
                copy::PR_TEXT_TAKE_SERVER,
                press_if(idle, action_click(on_action, PullRequestTextAction::TakeServerText)),
            )
        }))
        .child(button(
            ButtonKind::Primary,
            NEW_PR_CREATE_ID,
            if changed { copy::PR_TEXT_REPLACE } else { copy::SAVED_SAVE },
            press_if(idle, action_click(on_action, PullRequestTextAction::Save)),
        ));
    let escape = Rc::clone(on_action);
    Some(form_modal(
        (focus, scroll),
        modal_bar().child(section_title(copy::PR_TEXT_EDIT)),
        fields,
        footer,
        move |cx| escape(PullRequestTextAction::Escape, cx),
    ))
}

fn form_modal(
    (focus, scroll): (&FocusHandle, &ScrollHandle),
    header: Div,
    fields: Div,
    footer: Div,
    escape: impl Fn(&mut App) + 'static,
) -> AnyElement {
    modal_shell(
        &ModalShell {
            selector: NEW_PR_FORM_SELECTOR,
            width_px: theme::NEW_PR_MODAL_WIDTH_PX,
            height_px: theme::NEW_PR_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header,
            toolbar: div(),
            body: div().flex().flex_1().min_h_0().p_3().child(steady_scrollbar_frame(
                NEW_PR_SCROLL_ID,
                scroll,
                fields.id(NEW_PR_SCROLL_ID).debug_selector(|| NEW_PR_SCROLL_ID.to_owned()),
            )),
            footer,
        },
        move |_, _, cx| escape(cx),
    )
}

fn description<A: Clone + 'static>(
    (body, preview): (&str, bool),
    edit: fn(String) -> A,
    toggle_preview: A,
    on_action: &ActionHandler<A>,
) -> Div {
    let switch = button(
        ButtonKind::Secondary,
        NEW_PR_PREVIEW_ID,
        if preview { copy::NEW_PR_WRITE } else { copy::NEW_PR_PREVIEW },
        press_if(true, action_click(on_action, toggle_preview)),
    );
    let text = if preview {
        div().child(
            div()
                .h(px(theme::NEW_PR_BODY_HEIGHT_PX))
                .child(offline_markdown(NEW_PR_BODY_ID, body.to_owned()))
                .scroll_y(NEW_PR_PREVIEW_SCROLL_ID),
        )
    } else {
        div().child(
            text_input(
                NEW_PR_BODY_ID,
                body,
                copy::NEW_PR_BODY_PLACEHOLDER,
                edit_action(on_action, edit),
            )
            .multiline(theme::NEW_PR_BODY_HEIGHT_PX)
            .tab_navigates(),
        )
    };
    layout::column(layout::COMPACT)
        .child(
            layout::inline(layout::NORMAL)
                .justify_between()
                .child(muted_text(copy::NEW_PR_BODY_FIELD))
                .child(switch),
        )
        .child(text)
}

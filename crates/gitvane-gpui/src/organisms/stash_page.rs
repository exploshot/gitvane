use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};
use gpui_base::v_flex;
use gpui_component::scroll::Scrollable;

use crate::atoms::{
    ActionHandler, ButtonKind, SurfaceVariant, action_click, button, mono_text, muted_text, press,
    section_title, surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    REPOSITORY_CENTRE_SELECTOR, STASH_BASE_STRIP_SELECTOR, STASH_PAGE_SELECTOR,
};
use crate::model::StashCommand;
use crate::theme;

pub struct StashPage<'a> {
    pub reference: &'a str,
    pub message: &'a str,
    pub meta: &'a str,
    pub base: &'a str,
    pub confirming_drop: bool,
}

fn command_button(
    kind: ButtonKind,
    command: StashCommand,
    on_command: &ActionHandler<StashCommand>,
) -> Stateful<Div> {
    button(kind, command.id(), command.label(), press(action_click(on_command, command)))
}

fn drop_confirmation(reference: &str, on_command: &ActionHandler<StashCommand>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(section_title(copy::stash_drop_question(reference)))
        .child(muted_text(copy::DROP_STASH_WARNING).flex_1().min_w_0().truncate())
        .child(command_button(ButtonKind::Ghost, StashCommand::CancelDrop, on_command))
        .child(command_button(ButtonKind::Danger, StashCommand::ConfirmDrop, on_command))
}

fn action_row(on_command: &ActionHandler<StashCommand>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(command_button(ButtonKind::Primary, StashCommand::Apply, on_command))
        .child(command_button(ButtonKind::Secondary, StashCommand::Pop, on_command))
        .child(command_button(ButtonKind::Secondary, StashCommand::CopyPatch, on_command))
        .child(command_button(ButtonKind::Danger, StashCommand::AskDrop, on_command))
}

fn header(view: &StashPage<'_>, on_command: &ActionHandler<StashCommand>) -> Div {
    let actions = if view.confirming_drop {
        drop_confirmation(view.reference, on_command)
    } else {
        action_row(on_command)
    };
    v_flex()
        .debug_selector(|| STASH_PAGE_SELECTOR.to_owned())
        .gap_2()
        .px(px(theme::SPACE_16_PX))
        .py_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .child(muted_text(SharedString::from(view.reference.to_owned())))
                .child(section_title(SharedString::from(view.message.to_owned())).truncate()),
        )
        .child(muted_text(SharedString::from(view.meta.to_owned())))
        .child(actions)
}

fn base_strip(view: &StashPage<'_>, on_command: &ActionHandler<StashCommand>) -> Div {
    div()
        .debug_selector(|| STASH_BASE_STRIP_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .px(px(theme::SPACE_16_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(muted_text(copy::STASH_BASE_LABEL))
        .child(mono_text(SharedString::from(view.base.to_owned()), theme::palette().text))
        .child(text_action(
            StashCommand::ShowBase.id(),
            StashCommand::ShowBase.label(),
            press(action_click(on_command, StashCommand::ShowBase)),
        ))
}

pub fn stash_page(
    view: &StashPage<'_>,
    on_command: &ActionHandler<StashCommand>,
    parts: Div,
    files: Option<Scrollable<Div>>,
    diff: Div,
) -> Div {
    surface(SurfaceVariant::Island)
        .debug_selector(|| REPOSITORY_CENTRE_SELECTOR.to_owned())
        .flex_1()
        .child(header(view, on_command))
        .child(base_strip(view, on_command))
        .child(parts)
        .child(div().flex().flex_1().min_h_0().children(files).child(diff.flex_1().min_w_0()))
}

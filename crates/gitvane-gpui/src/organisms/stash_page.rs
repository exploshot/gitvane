use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, SurfaceVariant, TooltipExt, action_press, action_press_if, button,
    mono_text, muted_text, section_title, surface, text_action,
};
use crate::copy;
use crate::element_ids::{STASH_DROP_DETAIL_ID, STASH_PAGE_SELECTOR};
use crate::model::{StashCommand, StashDropPrompt};
use crate::theme;

pub struct StashPage<'a> {
    pub reference: &'a str,
    pub message: &'a str,
    pub meta: &'a str,
    pub base: &'a str,
    pub drop_prompt: Option<&'a StashDropPrompt>,
    pub refused: Option<SharedString>,
}

fn command_button(
    kind: ButtonKind,
    command: StashCommand,
    on_command: &ActionHandler<StashCommand>,
) -> Stateful<Div> {
    button(kind, command.id(), command.label(), action_press(on_command, command))
}

fn drop_confirmation(
    reference: &str,
    prompt: &StashDropPrompt,
    on_command: &ActionHandler<StashCommand>,
) -> Div {
    let detail: SharedString =
        [copy::DROP_STASH_WARNING.as_str(), prompt.detail().as_ref()].join(" ").into();
    let confirm = StashCommand::ConfirmDrop;
    let press = action_press_if(prompt.check.confirmable, on_command, confirm);
    layout::inline(layout::NORMAL)
        .child(section_title(copy::stash_drop_question(reference)))
        .child(
            muted_text(detail.clone())
                .id(STASH_DROP_DETAIL_ID)
                .flex_1()
                .min_w_0()
                .truncate()
                .hint(detail),
        )
        .child(command_button(ButtonKind::Ghost, StashCommand::CancelDrop, on_command))
        .child(button(ButtonKind::Danger, confirm.id(), confirm.label(), press))
}

fn action_row(refused: Option<&SharedString>, on_command: &ActionHandler<StashCommand>) -> Div {
    let writing = |kind, command: StashCommand| {
        let click = action_press_if(refused.is_none(), on_command, command);
        button(kind, command.id(), command.label(), click)
            .when_some(refused.cloned(), |button, reason| button.hint(reason))
    };
    layout::inline(layout::NORMAL)
        .child(writing(ButtonKind::Primary, StashCommand::Apply))
        .child(writing(ButtonKind::Secondary, StashCommand::Pop))
        .child(command_button(ButtonKind::Secondary, StashCommand::CopyPatch, on_command))
        .child(writing(ButtonKind::Danger, StashCommand::AskDrop))
}

fn header(view: &StashPage<'_>, on_command: &ActionHandler<StashCommand>) -> Div {
    let actions = match view.drop_prompt {
        Some(prompt) => drop_confirmation(view.reference, prompt, on_command),
        None => action_row(view.refused.as_ref(), on_command),
    };
    v_flex()
        .debug_selector(|| STASH_PAGE_SELECTOR.to_owned())
        .gap_2()
        .px(px(theme::SPACE_16_PX))
        .py_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            layout::row(layout::NORMAL)
                .items_baseline()
                .child(muted_text(SharedString::from(view.reference.to_owned())))
                .child(section_title(SharedString::from(view.message.to_owned())).truncate()),
        )
        .child(muted_text(SharedString::from(view.meta.to_owned())))
        .child(actions)
}

fn base_strip(view: &StashPage<'_>, on_command: &ActionHandler<StashCommand>) -> Div {
    layout::inline(layout::NORMAL)
        .px(px(theme::SPACE_16_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(muted_text(copy::STASH_BASE_LABEL))
        .child(mono_text(SharedString::from(view.base.to_owned()), theme::palette().text))
        .child(text_action(
            StashCommand::ShowBase.id(),
            StashCommand::ShowBase.label(),
            action_press(on_command, StashCommand::ShowBase),
        ))
}

pub fn stash_page(
    view: &StashPage<'_>,
    on_command: &ActionHandler<StashCommand>,
    parts: Div,
    files: Option<Stateful<Div>>,
    diff: Div,
) -> Div {
    surface(SurfaceVariant::Island)
        .flex_1()
        .child(header(view, on_command))
        .child(base_strip(view, on_command))
        .child(parts)
        .child(div().flex().flex_1().min_h_0().children(files).child(diff.flex_1().min_w_0()))
}

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, rgb};

use crate::atoms::{muted_text, section_title};
use crate::copy;
use crate::element_ids::ATTENTION_PANEL_SELECTOR;
use crate::model::{AttentionGroupView, AttentionState, AttentionView};
use crate::molecules::attention_row;
use crate::theme;

pub fn attention_panel(
    state: AttentionState,
    groups: &[AttentionGroupView],
    on_item: impl Fn(&AttentionView) -> Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
) -> Div {
    let body = match state {
        AttentionState::Empty => div().child(muted_text(copy::ATTENTION_EMPTY)),
        AttentionState::Checking => div().child(muted_text(copy::ATTENTION_CHECKING)),
        AttentionState::Clear => div().child(muted_text(copy::ATTENTION_CLEAR)),
        AttentionState::Groups => {
            div().flex().flex_col().gap_3().children(groups.iter().map(|group| {
                div()
                    .flex()
                    .flex_col()
                    .child(section_title(SharedString::from(group.heading)))
                    .children(group.items.iter().map(|item| {
                        let handler = on_item(item);
                        attention_row(item, move |event, window, cx| handler(event, window, cx))
                    }))
            }))
        }
    };
    div()
        .debug_selector(|| ATTENTION_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE))
        .child(section_title(copy::ATTENTION_TITLE))
        .child(body)
}

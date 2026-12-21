use std::cell::Cell;
use std::rc::Rc;

use gitvane_core::issue_references::ReferenceBinding;
use gpui::{
    App, ElementId, HighlightStyle, InteractiveText, Pixels, Point, SharedString, StyledText,
    Window, rgb,
};

use crate::model::issue_ranges;
use crate::theme;

#[derive(Clone, PartialEq, Eq)]
pub enum IssueClick {
    Card,
    Navigate,
    OpenCard(crate::model::CardTarget),
}

pub fn issue_click(window: &Window, cx: &App) -> IssueClick {
    if window.modifiers().secondary(cx) { IssueClick::Navigate } else { IssueClick::Card }
}

pub type IssueOpen = Rc<dyn Fn(&str, IssueClick, Point<Pixels>, &mut App)>;
pub type IssueHover = Rc<dyn Fn(&str, bool, Point<Pixels>, &mut App)>;

pub fn issue_text(text: impl Into<SharedString>, binding: ReferenceBinding) -> StyledText {
    let text: SharedString = text.into();
    let palette = theme::palette();
    let highlight = HighlightStyle {
        color: Some(rgb(palette.accent).into()),
        background_color: Some(palette.accent_bg.rgba().into()),
        ..HighlightStyle::default()
    };
    let marks = issue_ranges(&text, binding).map(|range| (range, highlight));
    StyledText::new(text.clone()).with_highlights(marks)
}

pub fn issue_links(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    binding: ReferenceBinding,
    on_open: IssueOpen,
    on_hover: IssueHover,
) -> InteractiveText {
    let text: SharedString = text.into();
    let (ranges, keys): (Vec<_>, Vec<_>) = issue_ranges(&text, binding)
        .filter_map(|range| {
            let key = SharedString::from(text.get(range.clone())?.to_owned());
            Some((range, key))
        })
        .unzip();
    let hover_ranges = ranges.clone();
    let hover_keys = keys.clone();
    let hovered = Cell::new(None::<usize>);
    InteractiveText::new(id, issue_text(text, binding))
        .on_click(ranges, move |index, window, cx| {
            let Some(key) = keys.get(index) else {
                return;
            };
            cx.stop_propagation();
            on_open(key, issue_click(window, cx), window.mouse_position(), cx)
        })
        .on_hover(move |character, _, window, cx| {
            let next =
                character.and_then(|at| hover_ranges.iter().position(|range| range.contains(&at)));
            let previous = hovered.replace(next);
            let pointer = window.mouse_position();
            if previous == next {
                if let Some(key) = next.and_then(|index| hover_keys.get(index)) {
                    on_hover(key, true, pointer, cx);
                }
                return;
            }
            for (index, entered) in [(previous, false), (next, true)] {
                if let Some(key) = index.and_then(|index| hover_keys.get(index)) {
                    on_hover(key, entered, pointer, cx);
                }
            }
        })
}

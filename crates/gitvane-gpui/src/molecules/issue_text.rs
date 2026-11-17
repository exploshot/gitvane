use std::ops::Range;
use std::rc::Rc;

use gitvane_core::issue_references::{ReferenceBinding, parse_issue_references};
use gpui::{
    App, ElementId, HighlightStyle, InteractiveText, Pixels, Point, SharedString, StyledText, rgb,
};

use crate::theme;

pub type IssueOpen = Rc<dyn Fn(&str, Point<Pixels>, &mut App)>;
pub type IssueHover = Rc<dyn Fn(&str, bool, Point<Pixels>, &mut App)>;

pub fn issue_ranges<'a>(
    text: &'a str,
    binding: ReferenceBinding<'a>,
) -> impl Iterator<Item = Range<usize>> + 'a {
    parse_issue_references(text)
        .into_iter()
        .filter(move |reference| reference.is_bound(&binding))
        .map(|reference| reference.range)
}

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
) -> InteractiveText {
    let text: SharedString = text.into();
    let (ranges, keys): (Vec<_>, Vec<_>) = issue_ranges(&text, binding)
        .filter_map(|range| {
            let key = SharedString::from(text.get(range.clone())?.to_owned());
            Some((range, key))
        })
        .unzip();
    InteractiveText::new(id, issue_text(text, binding)).on_click(
        ranges,
        move |index, window, cx| {
            let Some(key) = keys.get(index) else {
                return;
            };
            cx.stop_propagation();
            on_open(key, window.mouse_position(), cx)
        },
    )
}

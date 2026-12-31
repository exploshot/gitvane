use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ElementId, HighlightStyle, InteractiveText, MouseButton, Pixels, Point,
    SharedString, StyledText, Window, combine_highlights, div, px, rgb,
};

use crate::atoms::{TextWrap, TooltipExt, meta_text, press, pressable};
use crate::copy;
use crate::element_ids::{DIFF_TICKET_TEXT_ID, choice_id};
use crate::model::{Emphasis, WrappedText, comment_issue_ranges, issue_ranges};
use crate::molecules::content_layout as layout;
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

fn highlighted(text: SharedString, keys: &[Range<usize>], found: &[Range<usize>]) -> StyledText {
    let palette = theme::palette();
    let highlight = HighlightStyle {
        color: Some(rgb(palette.accent).into()),
        background_color: Some(palette.accent_bg.rgba().into()),
        ..HighlightStyle::default()
    };
    let found_highlight = HighlightStyle {
        background_color: Some(palette.found_bg.rgba().into()),
        ..HighlightStyle::default()
    };
    let marks = combine_highlights(
        keys.iter().map(|range| (range.clone(), highlight)),
        found.iter().map(|range| (range.clone(), found_highlight)),
    );
    let marks: Vec<_> = marks.collect();
    StyledText::new(text).with_highlights(marks)
}

pub fn issue_key_links(
    id: &'static str,
    keys: &[SharedString],
    on_open: Option<&IssueOpen>,
) -> Option<AnyElement> {
    let key_link = |(index, key): (usize, &SharedString)| {
        let label = meta_text(key.clone());
        let Some(on_open) = on_open else {
            return label.into_any_element();
        };
        let (key, on_open) = (key.clone(), Rc::clone(on_open));
        pressable(
            label.text_color(rgb(theme::palette().accent)),
            choice_id(id, index),
            press(move |_, window, cx| {
                on_open(&key, issue_click(window, cx), window.mouse_position(), cx)
            }),
        )
        .into_any_element()
    };
    (!keys.is_empty()).then(|| {
        layout::inline(px(theme::SPACE_8_PX))
            .id(id)
            .hint(copy::REVIEW_REFERENCED_ISSUE.as_str())
            .debug_selector(move || id.to_owned())
            .children(keys.iter().enumerate().map(key_link))
            .into_any_element()
    })
}

fn keyed(
    text: &str,
    ranges: impl IntoIterator<Item = Range<usize>>,
) -> (Vec<Range<usize>>, Rc<[SharedString]>) {
    let (ranges, keys): (Vec<_>, Vec<_>) = ranges
        .into_iter()
        .filter_map(|range| {
            let key = SharedString::from(text.get(range.clone())?.to_owned());
            Some((range, key))
        })
        .unzip();
    (ranges, keys.into())
}

fn open_clicked(
    keys: Rc<[SharedString]>,
    on_open: IssueOpen,
) -> impl Fn(usize, &mut Window, &mut App) {
    move |index, window, cx| {
        let Some(key) = keys.get(index) else {
            return;
        };
        cx.stop_propagation();
        on_open(key, issue_click(window, cx), window.mouse_position(), cx)
    }
}

pub fn issue_links(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    binding: ReferenceBinding,
    on_open: IssueOpen,
    on_hover: IssueHover,
) -> InteractiveText {
    let text: SharedString = text.into();
    let (ranges, keys) = keyed(&text, issue_ranges(&text, binding));
    let styled = highlighted(text, &ranges, &[]);
    interactive(id.into(), styled, ranges, keys, on_open, on_hover)
}

#[derive(Clone)]
pub struct TitleLinks {
    pub prefixes: Rc<[String]>,
    pub provider_path: Option<Rc<str>>,
    pub on_open: IssueOpen,
    pub on_hover: IssueHover,
}

pub fn linked_title(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    found: &[Range<usize>],
    links: Option<&TitleLinks>,
) -> AnyElement {
    let text: SharedString = text.into();
    let Some(links) = links else {
        return highlighted(text, &[], found).into_any_element();
    };
    let binding = ReferenceBinding {
        prefixes: &links.prefixes,
        provider_path: links.provider_path.as_deref(),
    };
    let (ranges, keys) = keyed(&text, issue_ranges(&text, binding));
    let styled = highlighted(text, &ranges, found);
    if ranges.is_empty() {
        return styled.into_any_element();
    }
    let on_open = Rc::clone(&links.on_open);
    let on_hover = Rc::clone(&links.on_hover);
    interactive(id.into(), styled, ranges, keys, on_open, on_hover).into_any_element()
}

fn interactive(
    id: ElementId,
    styled: StyledText,
    ranges: Vec<Range<usize>>,
    keys: Rc<[SharedString]>,
    on_open: IssueOpen,
    on_hover: IssueHover,
) -> InteractiveText {
    let hover_ranges = ranges.clone();
    let hover_keys = Rc::clone(&keys);
    let hovered = Cell::new(None::<usize>);
    InteractiveText::new(id, styled).on_click(ranges, open_clicked(keys, on_open)).on_hover(
        move |character, _, window, cx| {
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
        },
    )
}

pub type TicketHover = Rc<dyn Fn(&[SharedString], Option<usize>, Point<Pixels>, &mut App)>;

#[derive(Clone, Copy)]
pub struct TicketLinks<'a> {
    pub binding: ReferenceBinding<'a>,
    pub on_open: &'a IssueOpen,
    pub on_hover: &'a TicketHover,
}

impl TicketLinks<'_> {
    pub fn comment_wrap(
        &self,
        id: impl FnOnce() -> SharedString,
        text: &str,
        emphasis: &Emphasis,
    ) -> Option<TextWrap> {
        let (ranges, keys) = keyed(text, comment_issue_ranges(text, emphasis, self.binding));
        if ranges.is_empty() {
            return None;
        }
        let id = id();
        let on_open = Rc::clone(self.on_open);
        let on_hover = Rc::clone(self.on_hover);
        Some(Box::new(move |styled: StyledText, wrapped: &WrappedText| {
            let shown: Vec<_> = ranges.iter().map(|range| wrapped.shift(range)).collect();
            let layout = styled.layout().clone();
            let targets = shown.clone();
            let pointed = Rc::new(move |position: Point<Pixels>| {
                let at = layout.index_for_position(position).ok()?;
                targets.iter().position(|range| range.contains(&at))
            });
            let pressed = Rc::clone(&pointed);
            let text = InteractiveText::new(DIFF_TICKET_TEXT_ID, styled)
                .on_click(shown, open_clicked(Rc::clone(&keys), on_open));
            let on_move = Rc::clone(&on_hover);
            let moved_keys = Rc::clone(&keys);
            div()
                .id(id)
                .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                    if pressed(event.position).is_some() {
                        cx.stop_propagation();
                    }
                })
                .on_mouse_move(move |event, _, cx| {
                    on_move(&moved_keys, pointed(event.position), event.position, cx)
                })
                .on_hover(move |hovered, window, cx| {
                    if !*hovered {
                        on_hover(&keys, None, window.mouse_position(), cx)
                    }
                })
                .child(text)
                .into_any_element()
        }))
    }
}

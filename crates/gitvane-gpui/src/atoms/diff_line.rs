use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Div, ElementId, HighlightStyle, Hsla, MouseButton, Pixels, Point, SharedString, Stateful,
    UnderlineStyle, div, px, rgb, transparent_black,
};
use shared_types::DiffLineOrigin;

use crate::atoms::{press, pressable, wrapped_styled};
use crate::copy;
use crate::element_ids::{DIFF_GUTTER_SELECTOR, DIFF_MARKER_SELECTOR, DIFF_TOKEN_TEXT_ID};
use crate::model::{
    Emphasis, LineAnchor, LineToken, RangeGesture, SyntaxKind, TokenPointer, text_runs,
};
use crate::theme;

pub type TokenHover = Rc<dyn Fn(TokenPointer, Point<Pixels>, &mut App)>;
pub type RangeAction = Rc<dyn Fn(RangeGesture, &mut App)>;

pub fn ranged(
    body: Div,
    id: impl Into<ElementId>,
    anchor: LineAnchor,
    action: &RangeAction,
) -> Stateful<Div> {
    let on_key = Rc::clone(action);
    let on_down = Rc::clone(action);
    pressable(
        body,
        id,
        press(move |event, _, cx| {
            if event.is_keyboard() {
                on_key(RangeGesture::Activate(anchor), cx);
            }
        }),
    )
    .on_mouse_down(MouseButton::Left, move |event, _, cx| {
        on_down(RangeGesture::Begin { anchor, extend: event.modifiers.shift }, cx);
    })
}

pub fn range_background(origin: Option<DiffLineOrigin>) -> u32 {
    theme::composite(line_background(origin), theme::palette().range_bg)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LineFlow {
    pub x_px: f32,
    pub columns: Option<usize>,
    pub scroll: bool,
}

pub struct LineDecoration<'a> {
    pub tokens: &'a [LineToken],
    pub line: u32,
    pub on_token: &'a TokenHover,
}

pub fn line_background(origin: Option<DiffLineOrigin>) -> u32 {
    let palette = theme::palette();
    match origin {
        Some(DiffLineOrigin::Addition) => {
            theme::composite(palette.diff_surface, palette.diff_addition_bg)
        }
        Some(DiffLineOrigin::Deletion) => {
            theme::composite(palette.diff_surface, palette.diff_deletion_bg)
        }
        Some(DiffLineOrigin::Context) | None => palette.diff_surface,
    }
}

fn change_color(origin: Option<DiffLineOrigin>) -> Option<u32> {
    let palette = theme::palette();
    match origin {
        Some(DiffLineOrigin::Addition) => Some(palette.diff_addition_text),
        Some(DiffLineOrigin::Deletion) => Some(palette.diff_deletion_text),
        Some(DiffLineOrigin::Context) | None => None,
    }
}

pub fn line_foreground(origin: Option<DiffLineOrigin>) -> u32 {
    let palette = theme::palette();
    match origin {
        Some(DiffLineOrigin::Addition) => palette.diff_addition_text,
        Some(DiffLineOrigin::Deletion) => palette.diff_deletion_text,
        Some(DiffLineOrigin::Context) | None => palette.text,
    }
}

pub fn line_bar(origin: Option<DiffLineOrigin>, selected: bool) -> Hsla {
    match (selected, change_color(origin)) {
        (true, _) => rgb(theme::palette().accent).into(),
        (false, Some(color)) => rgb(color).into(),
        (false, None) => transparent_black(),
    }
}

fn marker(origin: Option<DiffLineOrigin>) -> &'static str {
    match origin {
        Some(DiffLineOrigin::Addition) => copy::DIFF_MARKER_ADDITION,
        Some(DiffLineOrigin::Deletion) => copy::DIFF_MARKER_DELETION,
        Some(DiffLineOrigin::Context) | None => copy::DIFF_MARKER_CONTEXT,
    }
}

fn syntax_color(kind: SyntaxKind) -> u32 {
    let palette = theme::palette();
    match kind {
        SyntaxKind::Keyword => palette.accent,
        SyntaxKind::String => palette.teal,
        SyntaxKind::Number => palette.warning,
        SyntaxKind::Comment => palette.text_muted,
    }
}

fn word_background(origin: Option<DiffLineOrigin>) -> Option<Hsla> {
    let palette = theme::palette();
    match origin {
        Some(DiffLineOrigin::Addition) => Some(palette.diff_addition_word_bg.rgba().into()),
        Some(DiffLineOrigin::Deletion) => Some(palette.diff_deletion_word_bg.rgba().into()),
        Some(DiffLineOrigin::Context) | None => None,
    }
}

fn highlights(
    text: &str,
    origin: Option<DiffLineOrigin>,
    emphasis: &Emphasis,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let changed = word_background(origin);
    text_runs(text, emphasis)
        .into_iter()
        .filter_map(|run| {
            let marked = changed.filter(|_| run.changed);
            (run.syntax.is_some() || marked.is_some()).then(|| {
                let style = HighlightStyle {
                    color: run.syntax.map(|kind| rgb(syntax_color(kind)).into()),
                    background_color: marked,
                    ..HighlightStyle::default()
                };
                (run.range, style)
            })
        })
        .collect()
}

pub fn gutter_background(origin: Option<DiffLineOrigin>) -> u32 {
    let palette = theme::palette();
    match origin {
        Some(DiffLineOrigin::Addition) => {
            theme::composite(palette.diff_gutter, palette.diff_gutter_addition_bg)
        }
        Some(DiffLineOrigin::Deletion) => {
            theme::composite(palette.diff_gutter, palette.diff_gutter_deletion_bg)
        }
        Some(DiffLineOrigin::Context) | None => palette.diff_gutter,
    }
}

fn gutter(number: Option<u32>, origin: Option<DiffLineOrigin>, wrapped: bool) -> Div {
    div()
        .debug_selector(|| DIFF_GUTTER_SELECTOR.to_owned())
        .h_full()
        .when(wrapped, Styled::items_start)
        .when(!wrapped, Styled::items_center)
        .bg(rgb(gutter_background(origin)))
        .w(px(theme::DIFF_GUTTER_WIDTH_PX))
        .flex_none()
        .flex()
        .justify_end()
        .px(px(theme::DIFF_GUTTER_PADDING_PX))
        .text_color(rgb(theme::palette().text_muted))
        .children(number.map(|number| SharedString::from(number.to_string())))
}

fn token_style(token: &LineToken) -> HighlightStyle {
    HighlightStyle {
        underline: Some(UnderlineStyle {
            thickness: px(theme::DEPENDENCY_TOKEN_UNDERLINE_PX),
            color: Some(rgb(token.tone.color()).into()),
            wavy: true,
        }),
        ..HighlightStyle::default()
    }
}

fn with_tokens(
    marks: Vec<(Range<usize>, HighlightStyle)>,
    tokens: &[LineToken],
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut bounds: Vec<usize> = marks
        .iter()
        .map(|(range, _)| range)
        .chain(tokens.iter().map(|token| &token.range))
        .flat_map(|range| [range.start, range.end])
        .collect();
    bounds.sort_unstable();
    bounds.dedup();
    bounds
        .windows(2)
        .filter_map(|pair| {
            let segment = pair[0]..pair[1];
            let base = marks.iter().find(|(range, _)| range.contains(&segment.start));
            let token = token_at(tokens, segment.start);
            let style = match (base, token) {
                (None, None) => return None,
                (Some((_, style)), None) => *style,
                (None, Some(token)) => token_style(token),
                (Some((_, style)), Some(token)) => {
                    HighlightStyle { underline: token_style(token).underline, ..*style }
                }
            };
            Some((segment, style))
        })
        .collect()
}

fn token_at(tokens: &[LineToken], index: usize) -> Option<&LineToken> {
    tokens.iter().find(|token| token.range.contains(&index))
}

pub fn diff_line(
    numbers: &[Option<u32>],
    origin: Option<DiffLineOrigin>,
    selected: bool,
    text: SharedString,
    emphasis: &Emphasis,
) -> Div {
    diff_line_row(numbers, origin, selected, text, emphasis, None, LineFlow::default())
}

pub fn scrolling_diff_line(
    numbers: &[Option<u32>],
    origin: Option<DiffLineOrigin>,
    text: SharedString,
    emphasis: &Emphasis,
) -> Div {
    diff_line_row(
        numbers,
        origin,
        false,
        text,
        emphasis,
        None,
        LineFlow { scroll: true, ..LineFlow::default() },
    )
}

pub fn decorated_diff_line(
    numbers: &[Option<u32>],
    origin: Option<DiffLineOrigin>,
    selected: bool,
    text: SharedString,
    emphasis: &Emphasis,
    decoration: Option<LineDecoration>,
    flow: LineFlow,
) -> Div {
    diff_line_row(numbers, origin, selected, text, emphasis, decoration, flow)
}

fn diff_line_row(
    numbers: &[Option<u32>],
    origin: Option<DiffLineOrigin>,
    selected: bool,
    text: SharedString,
    emphasis: &Emphasis,
    decoration: Option<LineDecoration>,
    flow: LineFlow,
) -> Div {
    let decoration = decoration.filter(|decoration| !decoration.tokens.is_empty());
    let marks = highlights(&text, origin, emphasis);
    let marks = match &decoration {
        Some(decoration) => with_tokens(marks, decoration.tokens),
        None => marks,
    };
    let (styled, wrapped) = wrapped_styled(text, marks, flow.columns);
    let layout = styled.layout().clone();
    let shifted = div().flex_none().ml(px(-flow.x_px)).child(styled);
    let body = match decoration {
        Some(decoration) => {
            let tokens = decoration.tokens.to_vec();
            let on_move = Rc::clone(decoration.on_token);
            let on_leave = Rc::clone(decoration.on_token);
            let line = decoration.line;
            div()
                .id((DIFF_TOKEN_TEXT_ID, decoration.line as usize))
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .on_mouse_move(move |event, _, cx| {
                    let key = layout
                        .index_for_position(event.position)
                        .ok()
                        .map(|index| wrapped.original(index))
                        .and_then(|index| token_at(&tokens, index))
                        .map(|token| token.key.as_str());
                    on_move(TokenPointer::Over(key), event.position, cx)
                })
                .on_hover(move |hovered, window, cx| {
                    if !*hovered {
                        on_leave(TokenPointer::Left(line), window.mouse_position(), cx)
                    }
                })
                .child(shifted)
                .into_any_element()
        }
        None => div()
            .flex_1()
            .when(!flow.scroll, |body| body.min_w_0().overflow_hidden())
            .child(shifted)
            .into_any_element(),
    };
    div()
        .flex()
        .flex_1()
        .h_full()
        .when(flow.columns.is_some(), |row| {
            row.items_start().line_height(px(theme::DIFF_ROW_HEIGHT_PX))
        })
        .when(flow.columns.is_none(), Styled::items_center)
        .whitespace_nowrap()
        .when(!flow.scroll, |row| row.min_w_0().overflow_hidden())
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::DIFF_FONT_PX))
        .bg(rgb(line_background(origin)))
        .border_l(px(theme::DIFF_BAR_WIDTH_PX))
        .border_color(line_bar(origin, selected))
        .text_color(rgb(line_foreground(origin)))
        .children(
            numbers.iter().copied().map(|number| gutter(number, origin, flow.columns.is_some())),
        )
        .child(
            div()
                .debug_selector(|| DIFF_MARKER_SELECTOR.to_owned())
                .w(px(theme::DIFF_MARKER_WIDTH_PX))
                .flex_none()
                .flex()
                .justify_center()
                .child(marker(origin)),
        )
        .child(body)
}

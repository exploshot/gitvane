use gpui::prelude::*;
use gpui::{Div, Role, ScrollHandle, SharedString, Stateful, div, px, rgb};

use crate::atoms::{action_press, control, named, scrolled_rows, text_action, virtual_list};
use crate::copy;
use crate::element_ids::{REVIEW_FIT_HERE_ID, REVIEW_FIT_LIST_ID, REVIEW_FIT_ROW_ID};
use crate::model::{Constellation, FitRow};
use crate::organisms::{CanvasAction, CanvasHandler};
use crate::theme;

pub struct ReviewFitList<'a> {
    pub constellation: &'a Constellation,
    pub selected: Option<usize>,
    pub scroll: &'a ScrollHandle,
}

struct Line {
    text: String,
    opens: Option<CanvasAction>,
    here: Option<CanvasAction>,
    indent: f32,
    muted: bool,
    selected: bool,
}

fn place(constellation: &Constellation, unit: usize) -> String {
    constellation
        .nodes()
        .get(unit)
        .map(|node| copy::constellation_location(&node.path, node.lines))
        .into_iter()
        .collect()
}

fn line(props: &ReviewFitList<'_>, row: &FitRow) -> Line {
    let plain = |text, indent, muted| Line {
        text,
        opens: None,
        here: None,
        indent,
        muted,
        selected: false,
    };
    let nodes = props.constellation.nodes();
    match row {
        FitRow::Step { title, parts } => plain(copy::fit_step(title, *parts), 0.0, false),
        FitRow::Part(unit) => Line {
            text: nodes
                .get(*unit)
                .map(|node| {
                    format!(
                        "{} \u{b7} {} \u{b7} {}",
                        copy::numbered_step_title(node.step, &node.title),
                        place(props.constellation, *unit),
                        copy::constellation_changes(node.additions, node.deletions),
                    )
                })
                .into_iter()
                .collect(),
            opens: Some(CanvasAction::OpenFile(*unit)),
            here: None,
            indent: theme::SPACE_12_PX,
            muted: false,
            selected: props.selected == Some(*unit),
        },
        FitRow::Link { own, link } => Line {
            text: nodes
                .get(link.unit)
                .map(|node| {
                    format!(
                        "{} \u{b7} {} \u{b7} {}",
                        copy::fit_link(
                            link.incoming,
                            node.step,
                            &node.title,
                            link.kind,
                            link.via.as_deref(),
                        ),
                        place(props.constellation, link.unit),
                        copy::FIT_FOUND_IN_CODE,
                    )
                })
                .into_iter()
                .collect(),
            opens: Some(CanvasAction::OpenUse { unit: link.unit, name: link.via.clone() }),
            here: Some(CanvasAction::OpenUse { unit: *own, name: link.via.clone() }),
            indent: theme::SPACE_12_PX * 2.0,
            muted: true,
            selected: false,
        },
        FitRow::More(count) => plain(copy::fit_more(*count), theme::SPACE_12_PX * 2.0, true),
        FitRow::Gap(gap) => plain(copy::fit_gap(*gap).to_owned(), theme::SPACE_12_PX * 2.0, true),
    }
}

fn row(index: usize, line: Line, height: f32, on_canvas: &CanvasHandler) -> Div {
    let palette = theme::palette();
    let text = SharedString::from(line.text);
    let element = div()
        .flex()
        .items_center()
        .h(px(height))
        .pl(px(theme::SPACE_8_PX + line.indent))
        .pr(px(theme::SPACE_8_PX))
        .when(line.muted, |element| element.text_color(rgb(palette.text_muted)))
        .when(line.selected, |element| element.bg(palette.accent_bg.rgba()))
        .child(div().min_w_0().truncate().child(text.clone()));
    let id = (REVIEW_FIT_ROW_ID, index);
    let main = match line.opens {
        Some(action) => control(element, id, Role::Button, text, action_press(on_canvas, action)),
        None => named(element.id(id), Role::ListItem, text),
    };
    let here = line.here.map(|action| {
        text_action(
            (REVIEW_FIT_HERE_ID, index),
            copy::FIT_THIS_SIDE,
            action_press(on_canvas, action),
        )
    });
    div().flex().items_center().child(main.flex_1().min_w_0()).children(here)
}

pub fn review_fit_list(props: &ReviewFitList<'_>, on_canvas: &CanvasHandler) -> Div {
    let rows = props.constellation.fit_rows();
    let height = theme::sized(theme::ROW_H_PX);
    let window = scrolled_rows(props.scroll, rows.len(), height);
    let shown = window
        .clone()
        .filter_map(|index| {
            let line = line(props, rows.get(index)?);
            Some(row(index, line, height, on_canvas).into_any_element())
        })
        .collect();
    div().flex().flex_col().min_h_0().child(virtual_list(
        REVIEW_FIT_LIST_ID,
        props.scroll,
        rows.len(),
        window,
        height,
        shown,
    ))
}

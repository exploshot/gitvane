use std::rc::Rc;

use gitvane_terminal::{
    CursorShapeKind, FindHit, ScreenSnapshot, TerminalCell, UnderlineStyle as TermUnderline,
};
use gpui::prelude::*;
use gpui::{
    App, BorderStyle, Bounds, Canvas, CursorStyle, Font, HitboxBehavior, Hsla, Pixels,
    StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, canvas, fill, outline, point,
    px, size,
};

use crate::model::{terminal_color_hsla, terminal_line_for_row};
use crate::theme::{self, Palette};

pub struct TerminalCanvasStyle {
    pub cell_width_px: f32,
    pub cell_height_px: f32,
    pub font_size_px: f32,
    pub font: Font,
    pub background: Hsla,
    pub cursor_color: Hsla,
    pub focused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalLinkHover {
    pub row: u16,
    pub start_column: u16,
    pub end_column: u16,
}

pub fn cell_bounds(
    area: Bounds<Pixels>,
    column: usize,
    row: u16,
    cell_width: f32,
    cell_height: f32,
) -> Bounds<Pixels> {
    Bounds::new(
        point(
            area.origin.x + px(column as f32 * cell_width),
            area.origin.y + px(f32::from(row) * cell_height),
        ),
        size(px(cell_width), px(cell_height)),
    )
}

fn same_color(a: Hsla, b: Hsla) -> bool {
    a.h == b.h && a.s == b.s && a.l == b.l && a.a == b.a
}

fn same_background(a: Option<Hsla>, b: Option<Hsla>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same_color(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn hit_covers(hit: Option<&FindHit>, display_offset: usize, row: u16, column: usize) -> bool {
    hit.is_some_and(|hit| {
        hit.line == terminal_line_for_row(display_offset, row)
            && (hit.start_column..hit.end_column).contains(&(column as u16))
    })
}

fn cell_background(
    palette: &Palette,
    cell: &TerminalCell,
    hit: bool,
    default_bg: Hsla,
) -> Option<Hsla> {
    if hit {
        return Some(palette.found_bg.rgba().into());
    }
    if cell.selected {
        return Some(palette.range_bg.rgba().into());
    }
    let background = terminal_color_hsla(palette, cell.background);
    let foreground = terminal_color_hsla(palette, cell.foreground);
    let resolved = if cell.inverse { foreground } else { background };
    (!same_color(resolved, default_bg)).then_some(resolved)
}

#[allow(clippy::too_many_arguments)]
fn paint_row_backgrounds(
    cells: &[TerminalCell],
    row: u16,
    display_offset: usize,
    search_hit: Option<&FindHit>,
    palette: &Palette,
    area: Bounds<Pixels>,
    style: &TerminalCanvasStyle,
    window: &mut Window,
) {
    let mut column = 0usize;
    while column < cells.len() {
        let Some(color) = cell_background(
            palette,
            &cells[column],
            hit_covers(search_hit, display_offset, row, column),
            style.background,
        ) else {
            column += 1;
            continue;
        };
        let run_start = column;
        while column < cells.len()
            && same_background(
                cell_background(
                    palette,
                    &cells[column],
                    hit_covers(search_hit, display_offset, row, column),
                    style.background,
                ),
                Some(color),
            )
        {
            column += 1;
        }
        let width = (column - run_start) as f32 * style.cell_width_px;
        let bounds = Bounds::new(
            point(
                area.origin.x + px(run_start as f32 * style.cell_width_px),
                area.origin.y + px(f32::from(row) * style.cell_height_px),
            ),
            size(px(width), px(style.cell_height_px)),
        );
        window.paint_quad(fill(bounds, color));
    }
}

fn underline_of(palette: &Palette, cell: &TerminalCell) -> Option<UnderlineStyle> {
    let thickness = match cell.underline {
        TermUnderline::None => return None,
        TermUnderline::Double => theme::SPLIT_LINE_ACTIVE_PX,
        _ => theme::SPLIT_LINE_PX,
    };
    Some(UnderlineStyle {
        thickness: px(thickness),
        color: cell.underline_color.map(|color| terminal_color_hsla(palette, color)),
        wavy: matches!(cell.underline, TermUnderline::Curly),
    })
}

fn text_run(palette: &Palette, cell: &TerminalCell, font: &Font, byte_len: usize) -> TextRun {
    let foreground = terminal_color_hsla(palette, cell.foreground);
    let background = terminal_color_hsla(palette, cell.background);
    let base_color = if cell.inverse { background } else { foreground };
    let color =
        if cell.dim { base_color.opacity(theme::TERMINAL_DIM_TEXT_OPACITY) } else { base_color };
    let font = if cell.bold { font.clone().bold() } else { font.clone() };
    TextRun {
        len: byte_len,
        font,
        color,
        background_color: None,
        underline: underline_of(palette, cell),
        strikethrough: cell.strikeout.then_some(StrikethroughStyle {
            thickness: px(theme::SPLIT_LINE_PX),
            color: Some(color),
        }),
    }
}

fn glyph_text(cell: &TerminalCell) -> String {
    let mut text = String::from(cell.glyph);
    text.extend(cell.marks.iter());
    text
}

#[allow(clippy::too_many_arguments)]
fn paint_glyph_run(
    cells: &[TerminalCell],
    row: u16,
    start_column: usize,
    width_factor: f32,
    palette: &Palette,
    area: Bounds<Pixels>,
    style: &TerminalCanvasStyle,
    window: &mut Window,
    cx: &mut App,
) {
    let mut text = String::new();
    let mut runs = Vec::with_capacity(cells.len());
    for cell in cells {
        let glyph = glyph_text(cell);
        runs.push(text_run(palette, cell, &style.font, glyph.len()));
        text.push_str(&glyph);
    }
    if text.is_empty() {
        return;
    }
    let force_width = px(style.cell_width_px * width_factor);
    let shaped = window.text_system().shape_line(
        text.into(),
        px(style.font_size_px),
        &runs,
        Some(force_width),
    );
    let origin =
        cell_bounds(area, start_column, row, style.cell_width_px, style.cell_height_px).origin;
    if let Err(error) =
        shaped.paint(origin, px(style.cell_height_px), TextAlign::Left, None, window, cx)
    {
        tracing::warn!(%error, "terminal glyph run failed to paint");
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphRun {
    pub start_column: usize,
    pub end_column: usize,
    pub width_factor: f32,
}

pub fn glyph_runs(cells: &[TerminalCell]) -> Vec<GlyphRun> {
    let mut runs = Vec::new();
    let mut column = 0usize;
    while column < cells.len() {
        let cell = &cells[column];
        if cell.wide_spacer || cell.hidden {
            column += 1;
            continue;
        }
        if cell.wide {
            runs.push(GlyphRun { start_column: column, end_column: column + 1, width_factor: 2.0 });
            column += 1;
            continue;
        }
        let run_start = column;
        while column < cells.len() {
            let candidate = &cells[column];
            if candidate.wide || candidate.wide_spacer || candidate.hidden {
                break;
            }
            column += 1;
        }
        runs.push(GlyphRun { start_column: run_start, end_column: column, width_factor: 1.0 });
    }
    runs
}

fn paint_row_text(
    cells: &[TerminalCell],
    row: u16,
    palette: &Palette,
    area: Bounds<Pixels>,
    style: &TerminalCanvasStyle,
    window: &mut Window,
    cx: &mut App,
) {
    for run in glyph_runs(cells) {
        paint_glyph_run(
            &cells[run.start_column..run.end_column],
            row,
            run.start_column,
            run.width_factor,
            palette,
            area,
            style,
            window,
            cx,
        );
    }
}

fn paint_cursor(
    snapshot: &ScreenSnapshot,
    style: &TerminalCanvasStyle,
    area: Bounds<Pixels>,
    window: &mut Window,
) {
    if !snapshot.cursor.visible {
        return;
    }
    let bounds = cell_bounds(
        area,
        usize::from(snapshot.cursor.column),
        snapshot.cursor.row,
        style.cell_width_px,
        style.cell_height_px,
    );
    match snapshot.cursor.shape {
        CursorShapeKind::Hidden => {}
        CursorShapeKind::Block if style.focused => {
            window.paint_quad(fill(bounds, style.cursor_color))
        }
        CursorShapeKind::Block | CursorShapeKind::HollowBlock => {
            window.paint_quad(outline(bounds, style.cursor_color, BorderStyle::Solid));
        }
        CursorShapeKind::Underline => {
            let height = px(theme::TERMINAL_CURSOR_UNDERLINE_HEIGHT_PX);
            let bar = Bounds::new(
                point(bounds.origin.x, bounds.origin.y + bounds.size.height - height),
                size(bounds.size.width, height),
            );
            window.paint_quad(fill(bar, style.cursor_color));
        }
        CursorShapeKind::Beam => {
            let bar = Bounds::new(
                bounds.origin,
                size(px(theme::TERMINAL_CURSOR_BEAM_WIDTH_PX), bounds.size.height),
            );
            window.paint_quad(fill(bar, style.cursor_color));
        }
    }
}

fn composing_cells(composing: &str, available_columns: usize) -> Vec<TerminalCell> {
    composing
        .chars()
        .take(available_columns)
        .map(|glyph| TerminalCell {
            glyph,
            underline: TermUnderline::Single,
            ..TerminalCell::default()
        })
        .collect()
}

fn paint_composing(
    composing: &str,
    snapshot: &ScreenSnapshot,
    palette: &Palette,
    area: Bounds<Pixels>,
    style: &TerminalCanvasStyle,
    window: &mut Window,
    cx: &mut App,
) {
    if composing.is_empty() || !snapshot.cursor.visible {
        return;
    }
    let start_column = usize::from(snapshot.cursor.column);
    let available = usize::from(snapshot.columns).saturating_sub(start_column);
    let cells = composing_cells(composing, available);
    if cells.is_empty() {
        return;
    }
    let background = cell_bounds(
        area,
        start_column,
        snapshot.cursor.row,
        style.cell_width_px * cells.len() as f32,
        style.cell_height_px,
    );
    window.paint_quad(fill(background, style.background));
    paint_glyph_run(
        &cells,
        snapshot.cursor.row,
        start_column,
        1.0,
        palette,
        area,
        style,
        window,
        cx,
    );
}

fn paint_link_hover(
    hover: TerminalLinkHover,
    palette: &Palette,
    area: Bounds<Pixels>,
    style: &TerminalCanvasStyle,
    window: &mut Window,
    hitbox: &gpui::Hitbox,
) {
    let columns = hover.end_column.saturating_sub(hover.start_column);
    if columns == 0 {
        return;
    }
    let bounds = cell_bounds(
        area,
        usize::from(hover.start_column),
        hover.row,
        style.cell_width_px * f32::from(columns),
        style.cell_height_px,
    );
    let underline = Bounds::new(
        point(bounds.origin.x, bounds.origin.y + bounds.size.height - px(theme::SPLIT_LINE_PX)),
        size(bounds.size.width, px(theme::SPLIT_LINE_PX)),
    );
    window.paint_quad(fill(underline, Hsla::from(gpui::rgb(palette.text))));
    window.set_cursor_style(CursorStyle::PointingHand, hitbox);
}

pub fn terminal_canvas(
    snapshot: Rc<ScreenSnapshot>,
    palette: Palette,
    style: TerminalCanvasStyle,
    search_hit: Option<FindHit>,
    link_hover: Option<TerminalLinkHover>,
    composing: Option<String>,
) -> Canvas<gpui::Hitbox> {
    canvas(
        |area, window, _cx| window.insert_hitbox(area, HitboxBehavior::Normal),
        move |area, hitbox, window, cx| {
            window.paint_quad(fill(area, style.background));
            for row in 0..snapshot.rows {
                paint_row_backgrounds(
                    snapshot.row(row),
                    row,
                    snapshot.display_offset,
                    search_hit.as_ref(),
                    &palette,
                    area,
                    &style,
                    window,
                );
            }
            paint_cursor(&snapshot, &style, area, window);
            for row in 0..snapshot.rows {
                paint_row_text(snapshot.row(row), row, &palette, area, &style, window, cx);
            }
            if let Some(composing) = &composing {
                paint_composing(composing, &snapshot, &palette, area, &style, window, cx);
            }
            if let Some(hover) = link_hover {
                paint_link_hover(hover, &palette, area, &style, window, &hitbox);
            }
        },
    )
    .absolute()
    .size_full()
}

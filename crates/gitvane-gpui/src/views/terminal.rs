mod input;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gitvane_terminal::{
    FindHit, GridSize, MAX_COLUMNS, MAX_ROWS, MIN_COLUMNS, MIN_ROWS, ScrollBy, Session,
    TerminalLink, TerminalLinkKind,
};
use gpui::accesskit::ActionData;
use gpui::prelude::*;
use gpui::{
    AccessibleAction, Bounds, Context, ElementInputHandler, Entity, EventEmitter, FocusHandle,
    Focusable, Font, FontFeatures, Hsla, MouseButton, Pixels, Render, Role, Size, Window, canvas,
    div, px, rgb,
};
use shared_errors::Error;

use crate::atoms::{TerminalCanvasStyle, TerminalLinkHover, TooltipExt, terminal_canvas};
use crate::copy;
use crate::element_ids::{TERMINAL_KEY_CONTEXT, terminal_surface_content_id, terminal_surface_id};
use crate::model::{LoadGate, TerminalPanelAction, TerminalTabId, terminal_row_for_line};
use crate::theme;

pub use input::TerminalPasteRequest;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ArmedLink {
    line: i32,
    link: TerminalLink,
}

#[derive(Clone)]
pub enum TerminalViewEvent {
    Bell,
    Ended,
    LinkActivated(TerminalLinkKind, PathBuf),
    PasteNeedsConfirmation(TerminalPasteRequest),
    InputRejected(Error),
    PanelAction(TerminalPanelAction),
}

type SearchSummary = (Option<usize>, usize);

pub struct TerminalView {
    id: TerminalTabId,
    session: Session,
    snapshot: Rc<gitvane_terminal::ScreenSnapshot>,
    size: GridSize,
    glyph_size_px: (f32, f32),
    focus: FocusHandle,
    pub(super) scroll_remainder: f32,
    surface_bounds: Rc<Cell<Bounds<Pixels>>>,
    composing: String,
    selecting: bool,
    search_hit: Option<FindHit>,
    search_query: Option<String>,
    search_summary: Option<(usize, usize)>,
    search_refreshing: bool,
    search_stepping: bool,
    search_refresh_due: bool,
    search_gate: LoadGate,
    font_size_px: f32,
    redacted: bool,
    ask_before_multiline_paste: bool,
    visible: bool,
    hovered_link: Option<ArmedLink>,
    pointer_inside: bool,
    armed_link: Option<ArmedLink>,
    ended_emitted: bool,
    ended_hint_shown: bool,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

fn terminal_font() -> Font {
    Font { features: FontFeatures::disable_ligatures(), ..gpui::font(theme::MONO_FONT_FAMILY) }
}

fn measure_cell(window: &mut Window, font_size_px: f32) -> (f32, f32) {
    let run = gpui::TextRun {
        len: 1,
        font: terminal_font(),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line("M".into(), px(font_size_px), &[run], None);
    (f32::from(shaped.width()), font_size_px * theme::TERMINAL_LINE_HEIGHT_FACTOR)
}

impl TerminalView {
    pub fn new(
        id: TerminalTabId,
        session: Session,
        font_size_px: f32,
        cx: &mut Context<Self>,
    ) -> Self {
        let watched = session.clone();
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            loop {
                watched.changed().await;
                let Some(view) = this.upgrade() else { return };
                if !view.update(cx, |view, cx| view.pull_change(cx)) {
                    return;
                }
            }
        })
        .detach();
        Self {
            id,
            session,
            snapshot: Rc::new(gitvane_terminal::ScreenSnapshot::default()),
            size: GridSize { columns: 0, rows: 0, cell_width: 0, cell_height: 0 },
            glyph_size_px: (0.0, 0.0),
            focus: cx.focus_handle(),
            scroll_remainder: 0.0,
            surface_bounds: Rc::default(),
            composing: String::new(),
            selecting: false,
            search_hit: None,
            search_query: None,
            search_summary: None,
            search_refreshing: false,
            search_stepping: false,
            search_refresh_due: false,
            search_gate: LoadGate::default(),
            font_size_px,
            redacted: false,
            ask_before_multiline_paste: true,
            visible: false,
            hovered_link: None,
            pointer_inside: false,
            armed_link: None,
            ended_emitted: false,
            ended_hint_shown: false,
        }
    }

    pub fn set_font_size(&mut self, font_size_px: f32, cx: &mut Context<Self>) {
        if self.font_size_px == font_size_px {
            return;
        }
        self.font_size_px = font_size_px;
        self.size = GridSize { columns: 0, rows: 0, cell_width: 0, cell_height: 0 };
        cx.notify();
    }

    pub fn set_redacted(&mut self, redacted: bool, cx: &mut Context<Self>) {
        if self.redacted != redacted {
            self.redacted = redacted;
            cx.notify();
        }
    }

    pub fn set_ask_before_multiline_paste(&mut self, ask: bool) {
        self.ask_before_multiline_paste = ask;
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.session.snapshot(Rc::make_mut(&mut self.snapshot));
            self.refresh_search_summary(cx);
            cx.notify();
        }
    }

    pub fn id(&self) -> TerminalTabId {
        self.id
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn search_hit(&self) -> Option<FindHit> {
        self.search_hit
    }

    pub fn search_summary(&self) -> Option<(usize, usize)> {
        self.search_summary
    }

    fn shell_directory(&self, cx: &mut Context<Self>) -> Option<PathBuf> {
        match self.session.working_directory() {
            Ok(directory) => Some(directory),
            Err(error) => {
                cx.emit(TerminalViewEvent::InputRejected(error));
                None
            }
        }
    }

    pub fn set_search_hit(&mut self, hit: Option<FindHit>, cx: &mut Context<Self>) {
        if let Some(hit) = hit {
            let desired_offset = (-hit.line).max(0);
            let delta = desired_offset - self.snapshot.display_offset as i32;
            if delta != 0
                && let Err(error) = self.session.scroll(ScrollBy::Lines(delta))
            {
                cx.emit(TerminalViewEvent::InputRejected(error));
            }
        }
        self.search_hit = hit;
        cx.notify();
    }

    pub fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search_gate.begin();
        self.search_stepping = false;
        self.search_refresh_due = false;
        self.search_query = None;
        self.search_summary = None;
        self.set_search_hit(None, cx);
    }

    pub fn step_search(
        &mut self,
        query: &str,
        direction: gitvane_terminal::FindDirection,
        cx: &mut Context<Self>,
    ) {
        let generation = self.search_gate.begin();
        self.search_stepping = true;
        let session = self.session.clone();
        let query = query.to_owned();
        let from = self.search_hit;
        self.search_query = Some(query.clone());
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let outcome = cx
                .background_spawn(async move {
                    let hit = session.find(&query, direction, from)?;
                    let summary = session.search_summary(&query, hit)?;
                    Ok::<_, Error>((hit, summary))
                })
                .await;
            let Some(view) = this.upgrade() else { return };
            view.update(cx, |view, cx| view.apply_search_step(generation, outcome, cx));
        })
        .detach();
    }

    fn apply_search_step(
        &mut self,
        generation: u64,
        outcome: Result<(Option<FindHit>, SearchSummary), Error>,
        cx: &mut Context<Self>,
    ) {
        if !self.search_gate.admits(generation) {
            return;
        }
        self.search_stepping = false;
        match outcome {
            Ok((hit, (position, total))) => {
                self.set_search_hit(hit, cx);
                self.search_summary = Some((position.map_or(0, |index| index + 1), total));
            }
            Err(error) => cx.emit(TerminalViewEvent::InputRejected(error)),
        }
        self.run_due_search_refresh(cx);
    }

    fn run_due_search_refresh(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.search_refresh_due) {
            self.refresh_search_summary(cx);
        }
    }

    fn refresh_search_summary(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.search_query.clone() else {
            return;
        };
        if self.search_refreshing || self.search_stepping {
            self.search_refresh_due = true;
            return;
        }
        let generation = self.search_gate.current();
        self.search_refreshing = true;
        let session = self.session.clone();
        let current = self.search_hit;
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let outcome =
                cx.background_spawn(async move { session.search_summary(&query, current) }).await;
            let Some(view) = this.upgrade() else { return };
            view.update(cx, |view, cx| view.apply_search_summary(generation, outcome, cx));
        })
        .detach();
    }

    fn apply_search_summary(
        &mut self,
        generation: u64,
        outcome: Result<SearchSummary, Error>,
        cx: &mut Context<Self>,
    ) {
        self.search_refreshing = false;
        match outcome {
            Ok((position, total)) if self.search_gate.admits(generation) => {
                self.search_summary = Some((position.map_or(0, |index| index + 1), total));
                cx.notify();
            }
            Ok(_) => {}
            Err(error) => cx.emit(TerminalViewEvent::InputRejected(error)),
        }
        self.run_due_search_refresh(cx);
    }

    fn pull_change(&mut self, cx: &mut Context<Self>) -> bool {
        let change = self.session.change();
        if self.visible {
            self.session.snapshot(Rc::make_mut(&mut self.snapshot));
        }
        if change.bell {
            cx.emit(TerminalViewEvent::Bell);
        }
        if change.ended.is_some() && !self.ended_emitted {
            self.ended_emitted = true;
            cx.emit(TerminalViewEvent::Ended);
        }
        if self.visible && change.screen_updated {
            self.refresh_search_summary(cx);
        }
        if self.visible {
            cx.notify();
        }
        !change.drained
    }

    fn layout_geometry(
        &mut self,
        available: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (cell_width, cell_height) = measure_cell(window, self.font_size_px);
        if cell_width <= 0.0 || cell_height <= 0.0 {
            return;
        }
        self.glyph_size_px = (cell_width, cell_height);
        let columns = ((f32::from(available.width) / cell_width).floor() as u16)
            .clamp(MIN_COLUMNS, MAX_COLUMNS);
        let rows =
            ((f32::from(available.height) / cell_height).floor() as u16).clamp(MIN_ROWS, MAX_ROWS);
        let size = GridSize {
            columns,
            rows,
            cell_width: cell_width as u16,
            cell_height: cell_height as u16,
        };
        if size == self.size {
            return;
        }
        self.size = size;
        if let Err(error) = self.session.resize(size) {
            cx.emit(TerminalViewEvent::InputRejected(error));
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let available = self.surface_bounds.get().size;
        if available.width > px(0.0) && available.height > px(0.0) {
            self.layout_geometry(available, window, cx);
        }
        let palette = theme::palette();
        let style = TerminalCanvasStyle {
            cell_width_px: self.glyph_size_px.0.max(1.0),
            cell_height_px: self.glyph_size_px.1.max(1.0),
            font_size_px: self.font_size_px,
            font: terminal_font(),
            background: Hsla::from(rgb(palette.diff_surface)),
            cursor_color: Hsla::from(rgb(palette.accent)),
            focused: self.focus.is_focused(window),
        };
        let snapshot = Rc::clone(&self.snapshot);
        let search_hit = self.search_hit;
        let link_hover = self.hovered_link.clone().and_then(|armed| {
            terminal_row_for_line(snapshot.display_offset, armed.line).map(|row| {
                TerminalLinkHover {
                    row,
                    start_column: armed.link.start_column,
                    end_column: armed.link.end_column,
                }
            })
        });
        let composing = (!self.composing.is_empty()).then(|| self.composing.clone());
        let hover_text = self.hovered_link.as_ref().map(|armed| link_hover_text(&armed.link.kind));
        let surface_bounds = Rc::clone(&self.surface_bounds);
        let entity = cx.entity();
        let selector_id = self.id;
        let redacted = self.redacted;
        div()
            .id(terminal_surface_id(selector_id))
            .debug_selector(move || terminal_surface_id(selector_id).to_string())
            .role(Role::Terminal)
            .aria_label(copy::TERMINAL_UNNAMED_TAB.as_str())
            .on_a11y_action(AccessibleAction::ReplaceSelectedText, {
                let entity = entity.clone();
                move |data, _, cx| {
                    if let Some(ActionData::Value(text)) = data {
                        entity.update(cx, |view, cx| view.replace_selected_text(text, cx));
                    }
                }
            })
            .size_full()
            .overflow_hidden()
            .key_context(TERMINAL_KEY_CONTEXT)
            .track_focus(&self.focus)
            .when_some(hover_text, |element, text| element.hint(text))
            .on_hover(cx.listener(Self::handle_hover_changed))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_modifiers_changed(cx.listener(Self::handle_modifiers_changed))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::handle_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::handle_mouse_down))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::handle_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::handle_mouse_up))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .on_mouse_move(cx.listener(Self::handle_mouse_move))
            .on_scroll(cx.listener(Self::handle_scroll_wheel))
            .child(
                canvas(
                    move |bounds, window, _| {
                        if surface_bounds.replace(bounds).size != bounds.size {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when(!redacted, |element| {
                element.child(
                    div()
                        .debug_selector(move || {
                            terminal_surface_content_id(selector_id).to_string()
                        })
                        .size_full()
                        .child(terminal_canvas(
                            snapshot, palette, style, search_hit, link_hover, composing,
                        ))
                        .child(input_overlay(entity)),
                )
            })
    }
}

fn link_hover_text(kind: &TerminalLinkKind) -> String {
    match kind {
        TerminalLinkKind::WebAddress(address) => address.clone(),
        TerminalLinkKind::CommitId(id) => id.clone(),
        TerminalLinkKind::FilePath { path, line, column } => {
            let mut text = path.clone();
            if let Some(line) = line {
                text.push(':');
                text.push_str(&line.to_string());
                if let Some(column) = column {
                    text.push(':');
                    text.push_str(&column.to_string());
                }
            }
            text
        }
    }
}

fn input_overlay(entity: Entity<TerminalView>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |area, (), window, cx| {
            let focus = entity.read(cx).focus.clone();
            window.handle_input(&focus, ElementInputHandler::new(area, entity.clone()), cx);
        },
    )
    .absolute()
    .size_full()
}

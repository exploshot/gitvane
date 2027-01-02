use crate::molecules::content_layout as layout;
use crate::symbols;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, KeyDownEvent, MouseButton,
    Pixels, Point, ScrollHandle, SharedString, Stateful, Window, div, px, rgb,
};
use shared_types::{DiffLineOrigin, DiffSide, LfsBlobStatus};

use crate::atoms::{
    AvatarSource, ClickHandler, HScroll, IconButtonKind, IconName, IconSize, LineDecoration,
    LineFlow, LineLayers, RangeAction, TokenHover, TooltipExt, decorated_diff_line, diff_line,
    flow_list, flow_top, flow_width_px, flow_window, focus_ring, hscrollbar, icon_button,
    icon_sized, jump_to_row, meta_text, muted_text, press, press_if, pressable, range_background,
    ranged, scrolled_rows, secondary_button, text_action, text_input, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    COMPARE_BASIS_ID, DIFF_BLAME_ID, DIFF_BLAME_UNAVAILABLE_ID, DIFF_BLOCK_ID, DIFF_CLOSE_ID,
    DIFF_EDIT_ID, DIFF_EMPTY_SELECTOR, DIFF_FOCUS_ID, DIFF_FOLD_ALL_ID, DIFF_HEADER_SELECTOR,
    DIFF_HISTORY_ID, DIFF_HUNK_SELECTOR, DIFF_LAYOUT_SPLIT_ID, DIFF_LAYOUT_UNIFIED_ID,
    DIFF_LESS_ALL_ID, DIFF_LIST_ID, DIFF_MODE_FILE_ID, DIFF_MORE_ID, DIFF_NEXT_HUNK_ID,
    DIFF_PATH_ID, DIFF_PREVIOUS_HUNK_ID, DIFF_TABLE_ID, DIFF_TABLE_NOTES_ID, DIFF_TEXT_ID,
    DIFF_WHITESPACE_ID, DIFF_WRAP_ID, FILE_VIEW_ID, FILE_VIEW_INPUT_SELECTOR, INSPECTION_LIST_ID,
    KEY_ESCAPE, REVIEW_MARK_TOGGLE_ID, diff_agent_marker_id, diff_context_id, diff_line_id,
    diff_line_selector, diff_more_selected, diff_note_marker_id, diff_ticket_id, file_revert_id,
    hunk_revert_id, lfs_download_id,
};
use crate::model::{
    AgentSuggestionRow, BlameLine, BlameModel, CodeNotesModel, ContextIntent,
    DependencyInsightsModel, DiffLayout, DiffLineView, DiffMode, DiffModel, DiffRow, DiffStatus,
    Emphasis, FileHeader, FilePaths, FileState, FileStats, InspectionModel, InspectionStatus,
    LfsDownloadTarget, LineAnchor, LineToken, Media, RangeGesture, RowHeights, TableState,
    TableSwitch, ThreadColumn, image_lfs_target, media_row_key, middle_ellipsis, sound_lfs_target,
    syntax_language, uasset_lfs_target,
};
use crate::molecules::{
    BlameCell, GapAction, HunkStep, HunkStepper, IssueHover, LfsDownloadState, OverflowItem,
    OverflowMenu, Segment, TicketLinks, blame_cell, blocked_hunk_action, context_gap, empty_state,
    file_stat_cells, hunk_actions, hunk_header, hunk_stepper, inspection_row, lfs_download_row,
    overflow_menu, padded_empty_state, review_mark_toggle, segmented_control,
};
use crate::organisms::node_canvas::measure_layer;
use crate::organisms::source_editor::{SourceEditor, source_editor};
use crate::organisms::{DetailIntent, IntentAction};
use crate::organisms::{TableView, table_head, table_line};
use crate::organisms::{
    ThreadAction, image_compare, image_sheet, inline_thread, sound_compare, uasset_compare,
};
use crate::theme::{self, ThemeStyle};
use gpui_base::{h_flex, v_flex};

pub type ChoiceAction<T> = Rc<dyn Fn(T, &mut App)>;
pub type LayoutAction = ChoiceAction<DiffLayout>;
pub type ModeAction = ChoiceAction<DiffMode>;
pub type FocusAction = Rc<dyn Fn(&mut App)>;
pub type CloseAction = Rc<dyn Fn(&mut Window, &mut App)>;
pub type HunkAction = Rc<dyn Fn(usize, Option<usize>, usize) -> Option<AnyElement>>;
pub type LfsDownloadAction = ChoiceAction<LfsDownloadTarget>;

fn revert_id(file: usize, hunk: Option<usize>) -> impl Into<ElementId> {
    match hunk {
        Some(hunk) => hunk_revert_id(file, hunk),
        None => file_revert_id(file),
    }
}

fn revert_label(hunk: Option<usize>) -> ::texts::Text {
    if hunk.is_some() { copy::HUNK_REVERT } else { copy::FILE_REVERT }
}

pub fn blocked_revert_action(reason: ::texts::Text) -> HunkAction {
    Rc::new(move |file: usize, hunk: Option<usize>, _chosen: usize| {
        let label = revert_label(hunk).as_str();
        let blocked = blocked_hunk_action(revert_id(file, hunk), label, reason.as_str());
        Some(blocked.into_any_element())
    })
}

pub fn revert_hunk_action<V: 'static>(
    entity: Entity<V>,
    revert: fn(&mut V, usize, Option<usize>, &mut Context<V>),
) -> HunkAction {
    Rc::new(move |file: usize, hunk: Option<usize>, _chosen: usize| {
        let entity = entity.clone();
        Some(
            hunk_actions(
                revert_id(file, hunk),
                revert_label(hunk),
                move |_, _, cx| entity.update(cx, |view, cx| revert(view, file, hunk, cx)),
                None,
                None,
            )
            .into_any_element(),
        )
    })
}
pub type LineAction = Rc<dyn Fn(LineAnchor, &mut App)>;
pub type ComposerBuilder = Rc<dyn Fn() -> AnyElement>;
pub type HunkStepAction = Rc<dyn Fn(bool, &mut App)>;

pub fn step_hunk(model: &DiffModel, scroll: &ScrollHandle, forward: bool) {
    let heights = model.row_heights(flow_width_px(scroll));
    let top = flow_top(scroll, &heights);
    if let Some(row) = model.hunk_step(top, forward) {
        jump_to_row(scroll, &heights, row);
    }
}

#[derive(Clone, Copy)]
pub struct AgentMarkers<'a> {
    pub suggestions: &'a [AgentSuggestionRow],
    pub on_open: &'a FocusAction,
    pub label: Option<::texts::Text>,
}

pub type LineMenuAction = Rc<dyn Fn(usize, u32, Point<Pixels>, &mut App)>;

#[derive(Clone, Copy)]
pub struct LineNotes<'a> {
    pub model: &'a CodeNotesModel,
    pub on_open: &'a ChoiceAction<String>,
    pub on_menu: &'a LineMenuAction,
}

#[derive(Clone, Copy)]
pub struct DependencyLens<'a> {
    pub model: &'a DependencyInsightsModel,
    pub on_token: &'a TokenHover,
}

#[derive(Clone, Copy)]
pub struct FileText<'a> {
    pub path: &'a str,
    pub content: &'a FileState,
}

#[derive(Clone, Copy)]
pub struct ReviewMarkControl<'a> {
    pub on: bool,
    pub available: bool,
    pub saving: bool,
    pub on_toggle: &'a FocusAction,
}

#[derive(Clone, Copy)]
pub struct BlameTools<'a> {
    pub revision: &'a str,
    pub on_blame: Option<&'a FocusAction>,
    pub on_blame_hover: &'a IssueHover,
    pub blame_highlight: Option<&'a str>,
    pub blame: &'a BlameModel,
    pub picture_of: &'a dyn Fn(&str) -> Option<AvatarSource>,
}

#[derive(Clone, Copy)]
pub struct DiffTools<'a> {
    pub file: FileText<'a>,
    pub on_mode: &'a ModeAction,
    pub on_history: Option<&'a FocusAction>,
    pub inspection: &'a InspectionModel,
    pub inspection_scroll: &'a ScrollHandle,
    pub on_navigate: &'a IntentAction,
    pub on_whitespace: Option<&'a FocusAction>,
}

pub struct Relation<'a> {
    pub label: ::texts::Text,
    pub switch: Option<(::texts::Text, &'a FocusAction)>,
}

pub struct DiffViewer<'a> {
    pub model: &'a DiffModel,
    pub scroll: &'a ScrollHandle,
    pub hunk_action: Option<&'a HunkAction>,
    pub line_action: Option<&'a LineAction>,
    pub range_action: Option<&'a RangeAction>,
    pub composer: Option<&'a ComposerBuilder>,
    pub focused: bool,
    pub on_focus: &'a FocusAction,
    pub on_close: &'a CloseAction,
    pub close_focus: &'a FocusHandle,
    pub on_edit: Option<&'a FocusAction>,
    pub tools: Option<DiffTools<'a>>,
    pub blame: Option<BlameTools<'a>>,
    pub on_context: &'a GapAction,
    pub on_less_all: &'a FocusAction,
    pub on_hunk_step: &'a HunkStepAction,
    pub on_wrap: &'a FocusAction,
    pub dependencies: Option<DependencyLens<'a>>,
    pub agent_markers: Option<AgentMarkers<'a>>,
    pub notes: Option<LineNotes<'a>>,
    pub on_thread: Option<&'a ThreadAction>,
    pub tickets: Option<TicketLinks<'a>>,
    pub review_mark: Option<ReviewMarkControl<'a>>,
    pub relation: Option<Relation<'a>>,
    pub on_lfs_download: &'a LfsDownloadAction,
}

fn agent_marker(
    view: &DiffLineView,
    split_old: Option<bool>,
    props: &DiffViewer,
) -> Option<Stateful<Div>> {
    let markers = props.agent_markers?;
    let suggestion = markers.suggestions.iter().find(|suggestion| {
        if split_old.is_some_and(|old| old != suggestion.old_side) {
            return false;
        }
        let (path, line) = match suggestion.old_side {
            true => (props.model.old_path(view.file), view.old_lineno),
            false => (props.model.new_path(view.file), view.new_lineno),
        };
        path == Some(suggestion.file_path.as_str()) && line == Some(suggestion.line)
    })?;
    let on_open = Rc::clone(markers.on_open);
    Some(
        pressable(
            div().px_1().text_color(rgb(theme::palette().accent)).child(symbols::DIFF_AGENT_MARKER),
            diff_agent_marker_id(&suggestion.id),
            press(move |_, _, cx| on_open(cx)),
        )
        .hint(match markers.label {
            Some(label) => SharedString::from(label),
            None => SharedString::from(suggestion.body.clone()),
        }),
    )
}

fn note_marker(
    file: usize,
    path: &str,
    line: u32,
    on_open: &ChoiceAction<String>,
) -> Stateful<Div> {
    let on_open = Rc::clone(on_open);
    let path = path.to_owned();
    pressable(
        h_flex()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(theme::DIFF_BAR_WIDTH_PX))
            .child(icon_sized(IconName::MessageSquare, IconSize::Chip, theme::palette().accent)),
        diff_note_marker_id(file, line),
        press(move |_, _, cx| on_open(path.clone(), cx)),
    )
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    .hint(copy::CODE_NOTES_MARKER_LABEL)
}

fn with_notes(row: Div, view: &DiffLineView, split_old: Option<bool>, props: &DiffViewer) -> Div {
    let target = props
        .notes
        .and_then(|notes| Some((notes, props.model.new_path(view.file)?, view.new_lineno?)));
    let Some((notes, path, line)) = target else {
        return row;
    };
    let file = view.file;
    let new_side = split_old != Some(true);
    let marker = (new_side && notes.model.marked(path, line, props.model.new_blob_oid(file)))
        .then(|| note_marker(file, path, line, notes.on_open));
    let on_menu = Rc::clone(notes.on_menu);
    row.relative()
        .on_mouse_down(MouseButton::Right, move |event, _, cx| {
            on_menu(file, line, event.position, cx)
        })
        .children(marker)
}

fn file_row(file: &FileHeader) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .gap_2()
        .px(px(theme::SPACE_16_PX))
        .bg(rgb(theme::palette().surface_raised))
        .type_primary()
        .child(div().truncate().child(file.title.clone()))
        .child(muted_text(file.status.label()))
        .children(file.comment_hint.map(|hint| div().truncate().child(muted_text(hint.as_str()))))
        .children(file.encoding.map(|label| div().ml_auto().child(muted_text(label.as_str()))))
}

fn pinned_bar(content: impl IntoElement) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(theme::sized(theme::ROW_H_DENSE_PX)))
        .flex()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(content)
}

fn lfs_download_state(
    target: &LfsDownloadTarget,
    model: &DiffModel,
    props: &DiffViewer,
) -> LfsDownloadState {
    if crate::model::lfs_download_too_large(target) {
        return LfsDownloadState::TooLarge { bytes: target.bytes };
    }
    if model.is_downloading_lfs(&target.oid) {
        return LfsDownloadState::Downloading;
    }
    let handler = Rc::clone(props.on_lfs_download);
    let click_target = target.clone();
    LfsDownloadState::Idle {
        label: copy::lfs_download_label(target.bytes).into(),
        on_click: Rc::new(move |cx: &mut App| handler(click_target.clone(), cx)),
    }
}

fn lfs_row(
    target: Option<&LfsDownloadTarget>,
    side: &str,
    model: &DiffModel,
    props: &DiffViewer,
) -> Option<Div> {
    let target = target?;
    let state = lfs_download_state(target, model, props);
    Some(lfs_download_row(lfs_download_id(&format!("{side}:{}", target.oid)), state))
}

fn block_slice(index: usize, slice: usize, rows: usize, content: impl IntoElement) -> Div {
    let remaining = rows.saturating_sub(slice) as f32 * theme::sized(theme::ROW_H_DENSE_PX);
    div().relative().w_full().h_full().child(
        div().absolute().top_0().left_0().right_0().h(px(remaining)).overflow_hidden().child(
            div()
                .id((DIFF_BLOCK_ID, index - slice))
                .relative()
                .top(px(-(slice as f32) * theme::sized(theme::ROW_H_DENSE_PX)))
                .child(content),
        ),
    )
}

fn thread_columns(column: ThreadColumn, content: Div) -> Div {
    let half = || layout::flexible().h_full();
    match column {
        ThreadColumn::Full => content,
        ThreadColumn::Old => div().flex().h_full().child(half().child(content)).child(half()),
        ThreadColumn::New => div().flex().h_full().child(half()).child(half().child(content)),
    }
}

fn selectable(body: Div, view: &DiffLineView, props: &DiffViewer) -> AnyElement {
    let Some(anchor) = view.anchor else {
        return body.into_any_element();
    };
    if let Some(action) = props.range_action {
        return ranged(body, diff_line_id(anchor), anchor, action)
            .debug_selector(|| diff_line_selector(anchor))
            .into_any_element();
    }
    match props.line_action {
        Some(action) => {
            let action = Rc::clone(action);
            pressable(body, diff_line_id(anchor), press(move |_, _, cx| action(anchor, cx)))
                .debug_selector(|| diff_line_selector(anchor))
                .into_any_element()
        }
        None => body.into_any_element(),
    }
}

fn line_tokens(view: &DiffLineView, props: &DiffViewer) -> Vec<LineToken> {
    match (props.dependencies, props.model.new_path(view.file)) {
        (Some(lens), Some(path)) => lens.model.line_tokens(path, view.new_lineno, &view.text),
        _ => Vec::new(),
    }
}

fn active_blame<'a>(props: &DiffViewer<'a>) -> Option<BlameTools<'a>> {
    props.blame.filter(|tools| tools.blame.ready())
}

fn line_cell(tools: BlameTools, line: &BlameLine, segment_start: bool) -> Div {
    blame_cell(BlameCell::Line {
        commit: &line.commit,
        first: line.first || segment_start,
        highlighted: tools.blame_highlight == Some(line.commit.sha.as_str()),
        line: line.number as usize,
        hover: tools.on_blame_hover,
        picture: line.picture(segment_start, tools.picture_of),
    })
}

fn blame_gutter(view: &DiffLineView, tools: BlameTools) -> Div {
    let line = view
        .new_lineno
        .filter(|_| view.origin != DiffLineOrigin::Deletion)
        .and_then(|number| tools.blame.line(number));
    match line {
        Some(line)
            if view.origin == DiffLineOrigin::Addition && line.commit.sha == tools.revision =>
        {
            blame_cell(if line.first || view.run_head { BlameCell::Chip } else { BlameCell::Blank })
        }
        Some(line) => line_cell(tools, line, view.run_head),
        None => blame_cell(BlameCell::Blank),
    }
}

fn gutter_row(gutter: Div, content: Div) -> Div {
    div().flex().flex_1().h_full().child(gutter).child(content.flex_1().min_w_0())
}

fn line_flow(props: &DiffViewer) -> LineFlow {
    let model = props.model;
    let width = flow_width_px(props.scroll);
    LineFlow {
        x_px: match model.flow().wrap() {
            true => 0.0,
            false => model.flow().x_px(model.max_hscroll(width)),
        },
        columns: model.wrap_columns(width),
        scroll: false,
    }
}

fn body_line(
    view: &DiffLineView,
    numbers: &[Option<u32>],
    origin: Option<DiffLineOrigin>,
    tokens: &[LineToken],
    split_old: Option<bool>,
    props: &DiffViewer,
) -> Div {
    let cell = split_old.map(|old| if old { DiffSide::Old } else { DiffSide::New });
    let in_range = props.model.range_marked(view, cell);
    let chosen = view.anchor.is_some_and(|anchor| props.model.is_chosen(anchor))
        || in_range
        || props.model.draft_marked(view, cell);
    let decoration = props.dependencies.and_then(|lens| {
        Some(LineDecoration { tokens, line: view.new_lineno?, on_token: lens.on_token })
    });
    let wrap = props.tickets.and_then(|tickets| {
        let id = || diff_ticket_id((cell, view.file), view.old_lineno, view.new_lineno);
        tickets.comment_wrap(id, &view.text, &view.emphasis)
    });
    let content = decorated_diff_line(
        numbers,
        origin,
        chosen,
        view.text.clone(),
        &view.emphasis,
        LineLayers { tokens: decoration, wrap },
        line_flow(props),
    )
    .when(in_range, |row| row.bg(rgb(range_background(origin))))
    .children(agent_marker(view, split_old, props))
    .children(whole_line_action(view, props));
    let content = with_notes(content, view, split_old, props);
    match active_blame(props).filter(|_| split_old != Some(true)) {
        Some(tools) => gutter_row(blame_gutter(view, tools), content)
            .when(view.origin == DiffLineOrigin::Deletion, |row| {
                row.opacity(theme::BLAME_DIMMED_OPACITY)
            }),
        None => content,
    }
}

fn whole_line_action(view: &DiffLineView, props: &DiffViewer) -> Option<Stateful<Div>> {
    let (file, old, number) = view.line_key();
    let line = usize::try_from(number.filter(|_| view.clipped)?).ok()?;
    let intent = ContextIntent::WholeLine { old };
    let show = Rc::clone(props.on_context);
    Some(
        text_action(
            diff_context_id(intent, file, line),
            copy::DIFF_SHOW_WHOLE_LINE.as_str(),
            press(move |_, _, cx| {
                cx.stop_propagation();
                show(file, line, intent, cx)
            }),
        )
        .flex_none(),
    )
}

fn line(view: &DiffLineView, old: bool, props: &DiffViewer) -> AnyElement {
    let number = if old { view.old_lineno } else { view.new_lineno };
    let origin = match view.origin {
        DiffLineOrigin::Context => None,
        other => Some(other),
    };
    let tokens = if old { Vec::new() } else { line_tokens(view, props) };
    selectable(body_line(view, &[number], origin, &tokens, Some(old), props), view, props)
}

fn side(view: &Option<DiffLineView>, old: bool, props: &DiffViewer) -> AnyElement {
    match view {
        Some(view) => line(view, old, props),
        None => {
            let blank =
                diff_line(&[None], None, false, SharedString::default(), &Emphasis::default());
            match active_blame(props).filter(|_| !old) {
                Some(_) => gutter_row(blame_cell(BlameCell::Blank), blank).into_any_element(),
                None => blank.into_any_element(),
            }
        }
    }
}

fn fold_toggle(props: &DiffViewer, file: usize, hunk: usize) -> AnyElement {
    let (glyph, label) = match props.model.hunk_folded(file, hunk) {
        true => (IconName::ChevronRight, copy::HUNK_EXPAND),
        false => (IconName::ChevronDown, copy::HUNK_COLLAPSE),
    };
    let toggle = Rc::clone(props.on_context);
    icon_button(
        diff_context_id(ContextIntent::Fold, file, hunk),
        glyph,
        label,
        IconButtonKind::Compact,
        press(move |_, _, cx| toggle(file, hunk, ContextIntent::Fold, cx)),
    )
    .into_any_element()
}

fn row(
    model: &DiffModel,
    view: &DiffRow,
    props: &DiffViewer,
    index: usize,
    leads_window: bool,
) -> AnyElement {
    match view {
        DiffRow::File(file) => file_row(file)
            .children(file.revert_file.and_then(|(file, blocked)| {
                let action = props.hunk_action.and_then(|build| build(file, None, 0))?;
                Some(match blocked {
                    Some(reason) => {
                        blocked_hunk_action(file_revert_id(file), copy::FILE_REVERT, reason)
                            .into_any_element()
                    }
                    None => action,
                })
            }))
            .into_any_element(),
        DiffRow::Gap(gap) => context_gap(gap, props.on_context).into_any_element(),
        DiffRow::Hunk { file, hunk, header } => {
            let chosen = model.chosen_count(*file, *hunk);
            let action = props
                .hunk_action
                .filter(|_| !model.stored_with_lfs(*file))
                .and_then(|build| build(*file, Some(*hunk), chosen));
            hunk_header(Some(fold_toggle(props, *file, *hunk)), header.clone(), action)
                .debug_selector(|| DIFF_HUNK_SELECTOR.to_owned())
                .into_any_element()
        }
        DiffRow::Unified(body) => {
            let numbers = [body.old_lineno, body.new_lineno];
            let tokens = line_tokens(body, props);
            selectable(
                body_line(body, &numbers, Some(body.origin), &tokens, None, props),
                body,
                props,
            )
        }
        DiffRow::Split { old, new } => div()
            .flex()
            .flex_1()
            .h_full()
            .child(side(old, true, props))
            .child(side(new, false, props))
            .into_any_element(),
        DiffRow::Binary { slice, notice } if *slice == 0 || leads_window => {
            let content = gpui_base::v_flex()
                .gap_2()
                .px(px(theme::SPACE_16_PX))
                .child(muted_text(notice.line.clone()))
                .children(lfs_row(notice.old.as_ref(), "old", model, props))
                .children(lfs_row(notice.new.as_ref(), "new", model, props));
            block_slice(index, *slice, theme::DIFF_BINARY_BLOCK_ROWS, content).into_any_element()
        }
        DiffRow::Binary { .. } => div().into_any_element(),
        DiffRow::ContentUnchanged => div()
            .px(px(theme::SPACE_16_PX))
            .child(muted_text(copy::DIFF_CONTENT_UNCHANGED))
            .into_any_element(),
        DiffRow::Thread { slice, block } if *slice == 0 || leads_window => {
            let content = block_slice(
                index,
                *slice,
                block.rows,
                inline_thread(block, props.on_thread, props.tickets),
            );
            thread_columns(block.column(model.layout()), content).into_any_element()
        }
        DiffRow::Thread { .. } => div().into_any_element(),
        DiffRow::Composer { slice } if *slice == 0 || leads_window => match props.composer {
            Some(build) => block_slice(
                index,
                *slice,
                theme::DIFF_COMPOSER_ROWS,
                div()
                    .h(px(theme::DIFF_COMPOSER_ROWS as f32 * theme::sized(theme::ROW_H_DENSE_PX)))
                    .child(build()),
            )
            .into_any_element(),
            None => div().into_any_element(),
        },
        DiffRow::Composer { .. } => div().into_any_element(),
        DiffRow::OutdatedHeading { count } => gpui_base::h_flex()
            .px(px(theme::SPACE_16_PX))
            .child(muted_text(copy::diff_outdated_heading(*count)))
            .into_any_element(),
        DiffRow::ImageSlice { slice, before, after } if *slice == 0 || leads_window => {
            let key = [before, after]
                .into_iter()
                .flatten()
                .map(|picture| picture.oid.as_str())
                .collect::<Vec<_>>()
                .join(symbols::IMAGE_KEY_SEPARATOR);
            let before_preview = model.preview(before.as_ref());
            let after_preview = model.preview(after.as_ref());
            let before_lfs = image_lfs_target(before.as_ref(), before_preview)
                .map(|target| lfs_download_state(&target, model, props));
            let after_lfs = image_lfs_target(after.as_ref(), after_preview)
                .map(|target| lfs_download_state(&target, model, props));
            let content = image_compare(
                before_preview,
                after_preview,
                before_lfs,
                after_lfs,
                model.layout(),
                key,
            );
            block_slice(index, *slice, theme::DIFF_IMAGE_BLOCK_ROWS, content).into_any_element()
        }
        DiffRow::ImageSlice { .. } => div().into_any_element(),
        DiffRow::MediaSlice { media, slice, before, after, before_target, after_target }
            if *slice == 0 || leads_window =>
        {
            let key = media_row_key(before.as_ref(), after.as_ref());
            let state = |target: Option<LfsDownloadTarget>| {
                target.map(|target| lfs_download_state(&target, model, props))
            };
            let content = match media {
                Media::Uasset => {
                    let before = model.uasset_preview(before.as_deref());
                    let after = model.uasset_preview(after.as_deref());
                    let before_lfs = state(uasset_lfs_target(before_target.as_ref(), before));
                    let after_lfs = state(uasset_lfs_target(after_target.as_ref(), after));
                    let layout = model.layout();
                    uasset_compare(before, after, before_lfs, after_lfs, layout, key)
                        .into_any_element()
                }
                Media::Sound => {
                    let before = model.sound_preview(before.as_deref());
                    let after = model.sound_preview(after.as_deref());
                    let before_lfs = state(sound_lfs_target(before_target.as_ref(), before));
                    let after_lfs = state(sound_lfs_target(after_target.as_ref(), after));
                    let layout = model.layout();
                    let decks = model.sound_decks();
                    sound_compare(before, after, before_lfs, after_lfs, layout, key, decks)
                        .into_any_element()
                }
            };
            block_slice(index, *slice, media.block_rows(), content).into_any_element()
        }
        DiffRow::MediaSlice { .. } => div().into_any_element(),
        DiffRow::Table { file, line, sheet } => {
            table_line(*file, sheet, *line, table_view(props), props.on_context)
        }
    }
}

fn table_view(props: &DiffViewer) -> TableView {
    let width_px = flow_width_px(props.scroll);
    TableView { x_px: props.model.flow().x_px(props.model.max_hscroll(width_px)), width_px }
}

fn table_switch(props: &DiffViewer, top: usize) -> Option<Div> {
    let TableSwitch { file, state } = props.model.table_switch(top)?;
    let tabled = state.is_some();
    let segment = |id: &'static str, label: &'static str, table: bool| {
        let show = Rc::clone(props.on_context);
        let scroll = props.scroll.clone();
        let heights = props.model.row_heights(flow_width_px(props.scroll));
        let header = props.model.file_row(file).filter(|row| *row < top);
        view_segment(id, label, tabled == table, move |_, _, cx| {
            if tabled == table {
                return;
            }
            if let Some(row) = header {
                jump_to_row(&scroll, &heights, row);
            }
            show(file, 0, ContextIntent::ShowTable(table), cx)
        })
    };
    let loading = state == Some(TableState::Loading);
    let label = if loading { copy::COMMON_LOADING } else { copy::COMMON_TABLE };
    let note = match &state {
        Some(TableState::Ready(sheet)) if !sheet.notes.is_empty() => Some(
            div()
                .id(DIFF_TABLE_NOTES_ID)
                .min_w_0()
                .truncate()
                .hint(sheet.notes.clone())
                .child(meta_text(sheet.notes.clone())),
        ),
        _ => None,
    };
    let switch = segmented_control(vec![
        segment(DIFF_TABLE_ID, label.as_str(), true),
        segment(DIFF_TEXT_ID, copy::COMMON_TEXT.as_str(), false),
    ]);
    Some(layout::inline(px(theme::SPACE_8_PX)).min_w_0().children(note).child(switch.flex_none()))
}

fn hunk_navigation(props: &DiffViewer, top: usize) -> Option<Div> {
    let (current, total) = props.model.hunk_position(top)?;
    let previous = Rc::clone(props.on_hunk_step);
    let next = Rc::clone(props.on_hunk_step);
    Some(hunk_stepper(
        HunkStepper {
            previous: HunkStep { id: DIFF_PREVIOUS_HUNK_ID, label: copy::HUNK_PREVIOUS.into() },
            next: HunkStep { id: DIFF_NEXT_HUNK_ID, label: copy::HUNK_NEXT.into() },
            position: SharedString::from(copy::diff_change_position(current, total)),
        },
        (
            press_if(props.model.hunk_step(top, false).is_some(), move |_, _, cx| {
                previous(false, cx)
            }),
            press_if(props.model.hunk_step(top, true).is_some(), move |_, _, cx| next(true, cx)),
        ),
    ))
}

fn breadcrumb(paths: FilePaths, compact: bool) -> Div {
    let palette = theme::palette();
    let name = match compact {
        true => middle_ellipsis(paths.name, theme::DIFF_HEADER_NAME_CHARS),
        false => paths.name.to_owned(),
    };
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap_2()
        .type_primary()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(
            div()
                .flex()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_color(rgb(palette.text_muted))
                        .child(paths.directory.to_owned()),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .truncate()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child(name),
                ),
        )
        .children(paths.renamed_from.filter(|_| !compact).map(|old| {
            div()
                .truncate()
                .text_color(rgb(palette.text_muted))
                .child(format!("{} {old}", copy::DIFF_RENAMED_FROM))
        }))
}

fn view_segment(
    id: &'static str,
    label: impl Into<Caption>,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Segment {
    let label: Caption = label.into();
    Segment {
        id: SharedString::from(id),
        label: SharedString::from(label),
        active,
        focus: None,
        on_click: press(on_click),
        reason: None,
    }
}

fn layout_segment(
    id: &'static str,
    layout: DiffLayout,
    active: bool,
    on_layout: &LayoutAction,
    on_mode: Option<&ModeAction>,
) -> Segment {
    let on_layout = Rc::clone(on_layout);
    let on_mode = on_mode.map(Rc::clone);
    view_segment(id, layout.label(), active, move |_, _, cx| {
        on_layout(layout, cx);
        if let Some(on_mode) = &on_mode {
            on_mode(DiffMode::Diff, cx);
        }
    })
}

fn view_switch(props: &DiffViewer, layout: DiffLayout, on_layout: &LayoutAction) -> Div {
    let model = props.model;
    let inspecting = props.tools.is_some_and(|tools| tools.inspection.is_open());
    let diff_active = !inspecting && model.mode == DiffMode::Diff;
    let on_mode = props.tools.map(|tools| tools.on_mode).filter(|_| !diff_active);
    let file_segment = props.tools.map(|tools| {
        let on_mode = Rc::clone(tools.on_mode);
        view_segment(
            DIFF_MODE_FILE_ID,
            copy::DIFF_MODE_FILE,
            !inspecting && model.mode == DiffMode::File,
            move |_, _, cx| on_mode(DiffMode::File, cx),
        )
    });
    let active =
        |candidate: DiffLayout| (props.tools.is_none() || diff_active) && layout == candidate;
    segmented_control(
        file_segment
            .into_iter()
            .chain([
                layout_segment(
                    DIFF_LAYOUT_UNIFIED_ID,
                    DiffLayout::Unified,
                    active(DiffLayout::Unified),
                    on_layout,
                    on_mode,
                ),
                layout_segment(
                    DIFF_LAYOUT_SPLIT_ID,
                    DiffLayout::Split,
                    active(DiffLayout::Split),
                    on_layout,
                    on_mode,
                ),
            ])
            .collect(),
    )
}

fn stat_cells(stats: FileStats) -> Div {
    div().flex().flex_none().items_center().gap_1().type_primary().children(
        header_stat_cells(stats)
            .into_iter()
            .map(|(text, color)| div().text_color(rgb(color)).child(text)),
    )
}

fn header_stat_cells(stats: FileStats) -> Vec<(String, u32)> {
    let FileStats::Lfs(status) = stats else { return file_stat_cells(stats) };
    let palette = theme::palette();
    let (size, state, color) = match status {
        LfsBlobStatus::Found { size } => (size, "", palette.text_muted),
        LfsBlobStatus::NotDownloaded { size } => {
            (size, copy::LFS_HEADER_NOT_DOWNLOADED.as_str(), palette.text_muted)
        }
        LfsBlobStatus::Damaged { size } => {
            (size, copy::LFS_HEADER_DAMAGED.as_str(), palette.danger)
        }
    };
    vec![(copy::stat_lfs_header(size, state), color)]
}

fn review_mark_control(control: ReviewMarkControl) -> Div {
    let toggle = Rc::clone(control.on_toggle);
    review_mark_toggle(
        REVIEW_MARK_TOGGLE_ID,
        control.on,
        control.available && !control.saving,
        (!control.available).then_some(copy::REVIEW_MARK_UNAVAILABLE.into()),
        move |_, _, cx| toggle(cx),
    )
}

fn menu_item(
    menu: &Rc<Cell<bool>>,
    id: &'static str,
    label: impl Into<Caption>,
    selected: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> OverflowItem {
    let label: Caption = label.into();
    let menu = Rc::clone(menu);
    OverflowItem {
        id: SharedString::from(id),
        label: SharedString::from(label),
        selected: selected.then(|| diff_more_selected(id)),
        on_click: Box::new(move |_, window, cx| {
            menu.set(false);
            run(window, cx);
            window.refresh();
        }),
    }
}

#[derive(Clone, Copy)]
enum HeaderTool {
    LessAll,
    FoldAll,
    Blame,
    History,
    Whitespace,
    Wrap,
}

const MENU_TOOLS: [HeaderTool; 6] = [
    HeaderTool::LessAll,
    HeaderTool::FoldAll,
    HeaderTool::History,
    HeaderTool::Blame,
    HeaderTool::Whitespace,
    HeaderTool::Wrap,
];

enum ToolLook {
    Button(IconName),
    Toggle(IconName),
    Segment,
}

struct HeaderAction {
    id: &'static str,
    label: ::texts::Text,
    selected: bool,
    look: ToolLook,
    run: Option<FocusAction>,
}

fn header_action(props: &DiffViewer, diff_mode: bool, tool: HeaderTool) -> Option<HeaderAction> {
    let model = props.model;
    let action = |id, label, selected, look, run: &FocusAction| HeaderAction {
        id,
        label,
        selected,
        look,
        run: Some(Rc::clone(run)),
    };
    match tool {
        HeaderTool::LessAll => (diff_mode && model.has_expanded_context()).then(|| {
            let look = ToolLook::Button(IconName::ChevronsUp);
            action(DIFF_LESS_ALL_ID, copy::DIFF_CONTEXT_LESS, false, look, props.on_less_all)
        }),
        HeaderTool::FoldAll => (diff_mode && model.has_hunks()).then(|| {
            let (glyph, label) = match model.all_folded() {
                true => (IconName::ChevronsUpDown, copy::HUNK_EXPAND_ALL),
                false => (IconName::ChevronsDownUp, copy::HUNK_COLLAPSE_ALL),
            };
            let fold = Rc::clone(props.on_context);
            let run: FocusAction = Rc::new(move |cx| fold(0, 0, ContextIntent::FoldAll, cx));
            action(DIFF_FOLD_ALL_ID, label, false, ToolLook::Button(glyph), &run)
        }),
        HeaderTool::Blame => props.blame.map(|tools| HeaderAction {
            id: DIFF_BLAME_ID,
            label: copy::DETAIL_BLAME,
            selected: tools.on_blame.is_some() && tools.blame.enabled(),
            look: ToolLook::Segment,
            run: tools.on_blame.map(Rc::clone),
        }),
        HeaderTool::History => props.tools.and_then(|tools| {
            let open = tools.inspection.is_open();
            let run = tools.on_history?;
            Some(action(DIFF_HISTORY_ID, copy::COMMON_HISTORY, open, ToolLook::Segment, run))
        }),
        HeaderTool::Whitespace => props.tools.filter(|_| diff_mode).and_then(|tools| {
            let look = ToolLook::Toggle(IconName::Pilcrow);
            let ignored = model.ignore_whitespace();
            let label = copy::DIFF_IGNORE_WHITESPACE;
            Some(action(DIFF_WHITESPACE_ID, label, ignored, look, tools.on_whitespace?))
        }),
        HeaderTool::Wrap => diff_mode.then(|| {
            let wrap = model.flow().wrap();
            action(DIFF_WRAP_ID, copy::COMMON_WRAP, wrap, ToolLook::Segment, props.on_wrap)
        }),
    }
}

fn tool_control(props: &DiffViewer, diff_mode: bool, tool: HeaderTool) -> Option<AnyElement> {
    let HeaderAction { id, label, selected, look, run } = header_action(props, diff_mode, tool)?;
    let unavailable = run.is_none();
    let on_click = run.and_then(|run| press(move |_, _, cx| run(cx)));
    let (glyph, kind) = match look {
        ToolLook::Button(glyph) => (glyph, IconButtonKind::Compact),
        ToolLook::Toggle(glyph) => (glyph, IconButtonKind::Toggle { pressed: selected }),
        ToolLook::Segment => {
            let control = segmented_control(vec![Segment {
                id: SharedString::from(id),
                label: SharedString::from(label),
                active: selected,
                focus: None,
                on_click,
                reason: None,
            }]);
            return Some(match tool {
                HeaderTool::Blame => control
                    .id(DIFF_BLAME_UNAVAILABLE_ID)
                    .when(unavailable, |control| {
                        control.hint(copy::BLAME_NEEDS_REPOSITORY.as_str())
                    })
                    .into_any_element(),
                _ => control.into_any_element(),
            });
        }
    };
    Some(icon_button(id, glyph, label, kind, on_click).into_any_element())
}

fn header_overflow(props: &DiffViewer, top: usize, diff_mode: bool) -> Option<Div> {
    let model = props.model;
    let menu = model.header_menu();
    let mut items = Vec::new();
    for (forward, id, label) in [
        (false, DIFF_PREVIOUS_HUNK_ID, copy::HUNK_PREVIOUS),
        (true, DIFF_NEXT_HUNK_ID, copy::HUNK_NEXT),
    ] {
        if diff_mode && model.hunk_step(top, forward).is_some() {
            let step = Rc::clone(props.on_hunk_step);
            items.push(menu_item(&menu, id, label, false, move |_, cx| step(forward, cx)));
        }
    }
    for tool in MENU_TOOLS {
        let Some(HeaderAction { id, label, selected, run: Some(run), .. }) =
            header_action(props, diff_mode, tool)
        else {
            continue;
        };
        items.push(menu_item(&menu, id, label, selected, move |_, cx| run(cx)));
    }
    if let Some(edit) = props.on_edit {
        let edit = Rc::clone(edit);
        let label = copy::DIFF_EDIT_IN_WORKING_DIRECTORY;
        items.push(menu_item(&menu, DIFF_EDIT_ID, label, false, move |_, cx| edit(cx)));
    }
    let toggled = Rc::clone(&menu);
    let dismissed = Rc::clone(&menu);
    overflow_menu(
        OverflowMenu {
            trigger_id: DIFF_MORE_ID,
            tooltip: copy::DIFF_MORE.into(),
            items,
            open: menu.get(),
            focus: None,
        },
        Box::new(move |_, window, _| {
            toggled.set(!toggled.get());
            window.refresh();
        }),
        move |_, window, _| {
            dismissed.set(false);
            window.refresh();
        },
    )
}

fn header_hint(props: &DiffViewer, top: usize, paths: &FilePaths, compact: bool) -> String {
    let mut lines = vec![format!("{}{}", paths.directory, paths.name)];
    if compact {
        lines.extend(paths.renamed_from.map(|old| format!("{} {old}", copy::DIFF_RENAMED_FROM)));
        let position = props.model.hunk_position(top);
        lines.extend(position.map(|(at, total)| copy::diff_change_position(at, total)));
        let no_blame = props.blame.is_some_and(|tools| tools.on_blame.is_none());
        lines.extend(no_blame.then(|| copy::BLAME_NEEDS_REPOSITORY.as_str().to_owned()));
    }
    lines.join(copy::DIFF_HINT_LINE_BREAK)
}

fn header_tools(props: &DiffViewer, top: usize, diff_mode: bool) -> Div {
    let control = |tool| tool_control(props, diff_mode, tool);
    let inspect = layout::inline(px(theme::SPACE_8_PX))
        .children([HeaderTool::Blame, HeaderTool::History].into_iter().filter_map(control));
    layout::inline(px(theme::SPACE_8_PX))
        .children(diff_mode.then(|| hunk_navigation(props, top)).flatten())
        .children([HeaderTool::LessAll, HeaderTool::FoldAll].into_iter().filter_map(control))
        .child(inspect)
        .children([HeaderTool::Whitespace, HeaderTool::Wrap].into_iter().filter_map(control))
}
fn diff_header(props: &DiffViewer, on_layout: &LayoutAction, top: usize) -> Div {
    let model = props.model;
    let focus = Rc::clone(props.on_focus);
    let close = Rc::clone(props.on_close);
    let diff_mode =
        props.tools.is_none_or(|tools| model.mode == DiffMode::Diff && !tools.inspection.is_open());
    let (focus_glyph, focus_label) = match props.focused {
        true => (IconName::Minimize2, copy::DIFF_RESTORE),
        false => (IconName::Maximize2, copy::DIFF_FOCUS),
    };
    let width = model.header_bounds().get().width;
    let compact = width > 0.0 && width < theme::DIFF_HEADER_COMPACT_BELOW_PX;
    let path = model.file_paths_at(top).map(|paths| {
        let hint = header_hint(props, top, &paths, compact);
        div()
            .id(DIFF_PATH_ID)
            .min_w_0()
            .overflow_hidden()
            .hint(hint)
            .child(breadcrumb(paths, compact))
    });
    layout::inline(px(theme::SPACE_8_PX))
        .relative()
        .justify_between()
        .px(px(theme::SPACE_16_PX))
        .py_1()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(measure_layer(model.header_bounds()))
        .child(div().flex().flex_1().min_w_0().children(path))
        .children(props.relation.as_ref().map(|relation| {
            div()
                .min_w_0()
                .truncate()
                .type_secondary()
                .text_color(rgb(theme::palette().text_muted))
                .child(relation.label)
        }))
        .children(props.relation.as_ref().and_then(|relation| relation.switch).map(
            |(label, switch)| {
                let switch = Rc::clone(switch);
                secondary_button(COMPARE_BASIS_ID, label, move |_, _, cx| switch(cx)).flex_none()
            },
        ))
        .children(model.file_stats_at(top).map(stat_cells))
        .children(props.on_edit.filter(|_| !compact).map(|edit| {
            let edit = Rc::clone(edit);
            secondary_button(DIFF_EDIT_ID, copy::DIFF_EDIT_IN_WORKING_DIRECTORY, move |_, _, cx| {
                edit(cx)
            })
        }))
        .children(diff_mode.then(|| table_switch(props, top)).flatten())
        .child(view_switch(props, model.layout(), on_layout).flex_none())
        .child(
            layout::inline(px(theme::SPACE_8_PX))
                .flex_none()
                .child(match compact {
                    true => div().children(header_overflow(props, top, diff_mode)),
                    false => header_tools(props, top, diff_mode),
                })
                .children(props.review_mark.map(review_mark_control))
                .child(icon_button(
                    DIFF_FOCUS_ID,
                    focus_glyph,
                    focus_label,
                    IconButtonKind::Compact,
                    press(move |_, _, cx| focus(cx)),
                ))
                .child(focus_ring(
                    icon_button(
                        DIFF_CLOSE_ID,
                        IconName::X,
                        copy::DIFF_CLOSE,
                        IconButtonKind::Compact,
                        press(move |_, window, cx| close(window, cx)),
                    ),
                    props.close_focus,
                )),
        )
        .when(model.subject().is_some(), |header| {
            header.debug_selector(|| DIFF_HEADER_SELECTOR.to_owned())
        })
}

fn file_body(file: FileText<'_>) -> AnyElement {
    let content = match file.content {
        FileState::Ready(content) => content,
        FileState::Drawing(preview) => return image_sheet(preview).into_any_element(),
        FileState::Loading => return pending_body(),
        FileState::Unavailable(reason) => {
            return empty_state(copy::FILE_VIEW_UNAVAILABLE, None, DIFF_EMPTY_SELECTOR)
                .children(reason.clone().map(muted_text))
                .p_3()
                .into_any_element();
        }
    };
    source_editor(SourceEditor {
        path: file.path,
        input: text_input(FILE_VIEW_ID, content, copy::SOURCE_PLACEHOLDER, |_, _, _| {})
            .language(syntax_language(file.path))
            .fill_height()
            .readonly(true)
            .selector(FILE_VIEW_INPUT_SELECTOR)
            .into_any_element(),
        dirty: false,
        saving: false,
        stale: false,
        actions: None,
    })
    .into_any_element()
}

fn pending_body() -> AnyElement {
    div().flex_1().debug_selector(|| DIFF_EMPTY_SELECTOR.to_owned()).into_any_element()
}

fn loading_body() -> AnyElement {
    super::provider_review::skeleton_column(theme::REVIEW_SKELETON_DIFF_LINES)
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .debug_selector(|| DIFF_EMPTY_SELECTOR.to_owned())
        .into_any_element()
}

fn click_with<T: Clone + 'static>(action: &ChoiceAction<T>, value: T) -> ClickHandler {
    let action = Rc::clone(action);
    Box::new(move |_, _, cx| action(value.clone(), cx))
}

fn inspection_list(
    scroll: &ScrollHandle,
    total: usize,
    window: Range<usize>,
    rows: Vec<AnyElement>,
) -> AnyElement {
    virtual_list(
        INSPECTION_LIST_ID,
        scroll,
        total,
        window,
        theme::sized(theme::ROW_H_DENSE_PX),
        rows,
    )
    .into_any_element()
}

fn inspection_body(tools: DiffTools) -> AnyElement {
    let inspection = tools.inspection;
    match inspection.status() {
        InspectionStatus::Closed | InspectionStatus::Loading | InspectionStatus::Failed => {
            pending_body()
        }
        InspectionStatus::Unavailable(reason) => {
            padded_empty_state(reason.line(), Some(reason.detail().into()), DIFF_EMPTY_SELECTOR)
        }
        InspectionStatus::Ready if inspection.is_empty() => {
            padded_empty_state(copy::INSPECTION_NO_HISTORY, None, DIFF_EMPTY_SELECTOR)
        }
        InspectionStatus::Ready => {
            let total = inspection.len();
            let window =
                scrolled_rows(tools.inspection_scroll, total, theme::sized(theme::ROW_H_DENSE_PX));
            let rows = inspection
                .visible(window.clone())
                .iter()
                .enumerate()
                .map(|(offset, row)| {
                    let navigate =
                        click_with(tools.on_navigate, DetailIntent::Navigate(row.sha.clone()));
                    let explain = click_with(
                        tools.on_navigate,
                        DetailIntent::ExplainFile { sha: row.sha.clone(), path: row.path.clone() },
                    );
                    inspection_row(window.start + offset, row, navigate, explain).into_any_element()
                })
                .collect();
            inspection_list(tools.inspection_scroll, total, window, rows)
        }
    }
}

fn blame_file_row(tools: BlameTools, line: &BlameLine) -> AnyElement {
    let text = diff_line(&[Some(line.number)], None, false, line.content.clone(), &line.emphasis);
    gutter_row(line_cell(tools, line, false), text).into_any_element()
}

fn blame_file_body(tools: BlameTools, scroll: &ScrollHandle) -> AnyElement {
    let blame = tools.blame;
    if blame.is_empty() {
        return padded_empty_state(copy::INSPECTION_NO_LINES, None, DIFF_EMPTY_SELECTOR);
    }
    let total = blame.len();
    let window = scrolled_rows(scroll, total, theme::sized(theme::ROW_H_DENSE_PX));
    let rows =
        blame.visible(window.clone()).iter().map(|line| blame_file_row(tools, line)).collect();
    inspection_list(scroll, total, window, rows)
}

fn diff_body(props: &DiffViewer, heights: &RowHeights, top: usize) -> AnyElement {
    let model = props.model;
    let notice = match model.status() {
        DiffStatus::Idle => Some(Some(copy::DIFF_IDLE)),
        DiffStatus::Loading => return loading_body(),
        DiffStatus::Failed => Some(None),
        DiffStatus::Unavailable => Some(Some(copy::COMMON_REPOSITORY_UNAVAILABLE)),
        DiffStatus::TooLarge => Some(Some(copy::DIFF_TOO_LARGE)),
        DiffStatus::Ready if model.is_empty() => Some(Some(copy::DIFF_NO_CHANGES)),
        DiffStatus::Ready => None,
    };
    match notice {
        Some(Some(line)) => padded_empty_state(line, None, DIFF_EMPTY_SELECTOR),
        Some(None) => pending_body(),
        None => {
            let window = flow_window(props.scroll, heights);
            let rows = model
                .visible(window.start..window.end)
                .iter()
                .enumerate()
                .map(|(position, view)| {
                    row(model, view, props, window.start + position, position == 0)
                })
                .collect();
            let pinned = model.pinned_header(top);
            let pinned_table = model
                .pinned_table(top)
                .map(|(file, sheet)| pinned_bar(table_head(file, sheet, table_view(props))));
            let scrolls = !model.flow().wrap() || model.has_tables();
            let hscroll = scrolls.then(|| HScroll {
                offset: model.flow().hscroll(),
                max_px: model.max_hscroll(flow_width_px(props.scroll)),
            });
            let scrollbar = hscroll.as_ref().and_then(|hscroll| hscrollbar(props.scroll, hscroll));
            v_flex()
                .relative()
                .flex_1()
                .min_h_0()
                .child(flow_list(DIFF_LIST_ID, props.scroll, heights, window, rows, hscroll))
                .children(scrollbar)
                .children(pinned.map(|header| pinned_bar(hunk_header(None, header.clone(), None))))
                .children(pinned_table)
                .into_any_element()
        }
    }
}

pub fn diff_viewer(props: &DiffViewer, on_layout: &LayoutAction) -> Div {
    props.model.set_gutter_px(if active_blame(props).is_some() {
        theme::BLAME_GUTTER_WIDTH_PX
    } else {
        0.0
    });
    let heights = props.model.row_heights(flow_width_px(props.scroll));
    let top = flow_top(props.scroll, &heights);
    let file_mode = props.model.mode == DiffMode::File;
    let body = match (props.tools, active_blame(props)) {
        (Some(tools), _) if tools.inspection.is_open() => inspection_body(tools),
        (Some(tools), Some(blame)) if file_mode => blame_file_body(blame, tools.inspection_scroll),
        (Some(tools), None) if file_mode => file_body(tools.file),
        _ => diff_body(props, &heights, top),
    };
    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .when_some(props.range_action.cloned(), |root, action| {
            root.on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ESCAPE {
                    action(RangeGesture::Clear, cx);
                }
            })
        })
        .child(diff_header(props, on_layout, top))
        .child(body)
}

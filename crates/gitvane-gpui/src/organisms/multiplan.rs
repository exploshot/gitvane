use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, Entity, FocusHandle, MouseButton, SharedString, Stateful, div, px, rgb,
};
use gpui_base::slider::SliderState;
use gpui_component::input::InputState;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ClickHandler, CountStyle, IconButtonKind, IconName,
    MouseDownHandler, ScrollRegion, SurfaceVariant, TextEditHandler, TooltipExt, avatar, badge,
    button, count_badge, count_pill, heading, icon_button, inline_row, input_field, meta_text,
    muted_text, opaque_surface, press, press_if, secondary_button, skeleton_line, surface,
    text_input, toggle, value_slider,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_ADD_PREFIX, MULTIPLAN_ADD_PRS_ID, MULTIPLAN_ADD_SELECTED_ID, MULTIPLAN_CREATE_ID,
    MULTIPLAN_CYCLE_FROM_PREFIX, MULTIPLAN_CYCLE_TO_PREFIX, MULTIPLAN_DELETE_CONFIRMATION,
    MULTIPLAN_DELETE_ID, MULTIPLAN_EMPTY_SELECTOR, MULTIPLAN_FOCUS_CLEAR_ID,
    MULTIPLAN_FOCUS_DETAILS_ID, MULTIPLAN_FOCUS_OPEN_ID, MULTIPLAN_FOCUS_SELECTOR,
    MULTIPLAN_FOCUS_UNBLOCKS_PREFIX, MULTIPLAN_FOCUS_WAITS_PREFIX, MULTIPLAN_GOAL_APPLY_ID,
    MULTIPLAN_GOAL_CANCEL_ID, MULTIPLAN_GOAL_ID, MULTIPLAN_GOAL_OPEN_ID, MULTIPLAN_GOAL_SELECTOR,
    MULTIPLAN_GRAPH_SELECTOR, MULTIPLAN_LENS_PREFIX, MULTIPLAN_LENS_ROW_ID,
    MULTIPLAN_NEARBY_LIST_ID, MULTIPLAN_NEARBY_ROW_PREFIX, MULTIPLAN_NEARBY_SELECTOR,
    MULTIPLAN_NODE_PREFIX, MULTIPLAN_POINTER_HIDE_ID, MULTIPLAN_POINTER_SHOW_ID,
    MULTIPLAN_PRESENCE_PREFIX, MULTIPLAN_QUEUE_ACTION_PREFIX, MULTIPLAN_QUEUE_LIST_ID,
    MULTIPLAN_QUEUE_ROW_PREFIX, MULTIPLAN_QUEUE_SEARCH_ID, MULTIPLAN_QUEUE_SELECTOR,
    MULTIPLAN_QUEUE_TOGGLE_ID, MULTIPLAN_REFRESH_ID, MULTIPLAN_RELEASE_OFFLINE_ID,
    MULTIPLAN_RETRY_ID, MULTIPLAN_REVISION_SELECTOR, MULTIPLAN_SIDE_SCROLL_ID,
    MULTIPLAN_STACK_CANCEL_ID, MULTIPLAN_STACK_CHOICE_PREFIX, MULTIPLAN_STACK_OPEN_ID,
    MULTIPLAN_TAKE_OFFLINE_ID, MULTIPLAN_TITLE_ID, MULTIPLAN_TOTALS_SELECTOR,
    MULTIPLAN_VIEW_SELECTOR, MULTIPLAN_WINDOW_APPLY_ID, MULTIPLAN_WINDOW_CHIP_ID,
    MULTIPLAN_WINDOW_DAY_PREFIX, MULTIPLAN_WINDOW_ENABLED_ID, MULTIPLAN_WINDOW_END_ID,
    MULTIPLAN_WINDOW_SELECTOR, MULTIPLAN_WINDOW_START_ID, MULTIPLAN_WINDOW_ZONE_ID, prefixed_id,
};
use crate::model::{
    CanvasBounds, DetailLevel, EdgeLabels, MINIMAP_MARGIN_PX, MINIMAP_WIDTH_PX, MultiplanAction,
    MultiplanAnalysisView, MultiplanGraphNodeView, MultiplanGraphView, MultiplanLens,
    MultiplanLoad, MultiplanPopover, MultiplanQueueRow, MultiplanTab, Rect, WindowField, initials,
    minimap_shown, stack_label,
};
use crate::molecules::{
    DropdownAlign, FlowNodeCard, centred_empty_state, dropdown_host, flow_node_card,
    offline_actions, panel_header, queue_row, section_caption, selectable_tab, step_circle,
};
use crate::organisms::multiplan_edit::{
    WaitLinks, card_editor, new_pr_form, programme_editor, repository_chooser,
};
use crate::organisms::{
    CanvasHandler, CanvasLight, LayerFocus, canvas_layers, discard_confirmation, framed_canvas,
    visible_cards,
};
use crate::theme;
use gpui_base::v_flex;

type Act = ActionHandler<MultiplanAction>;

pub struct MultiplanHandlers<'a> {
    pub on_action: &'a Act,
    pub nearby_search: &'a Entity<InputState>,
    pub canvas_bounds: &'a CanvasBounds,
    pub canvas_focus: &'a FocusHandle,
    pub on_canvas: &'a CanvasHandler,
    pub revision: Option<AnyElement>,
    pub link_offer: Option<AnyElement>,
}

pub fn revision_scrubber(line: String, state: &Entity<SliderState>, cx: &App) -> AnyElement {
    inline_row()
        .debug_selector(|| MULTIPLAN_REVISION_SELECTOR.to_owned())
        .child(meta_text(line))
        .child(div().w(px(theme::MULTIPLAN_REVISION_SLIDER_WIDTH_PX)).child(value_slider(
            state,
            copy::MULTIPLAN_REVISION,
            cx,
        )))
        .into_any_element()
}

fn tap(on: &Act, action: MultiplanAction) -> ClickHandler {
    let on = Rc::clone(on);
    Box::new(move |_, _, cx| on(action.clone(), cx))
}

fn edit(on: &Act, build: impl Fn(String) -> MultiplanAction + 'static) -> TextEditHandler {
    let on = Rc::clone(on);
    Box::new(move |text, _, cx| on(build(text), cx))
}

fn dismiss(on: &Act) -> MouseDownHandler {
    let on = Rc::clone(on);
    Box::new(move |_, _, cx| on(MultiplanAction::DismissPopover, cx))
}

fn section(title: &'static str, count: Option<String>) -> Div {
    surface(SurfaceVariant::Standard)
        .p_3()
        .gap_2()
        .child(panel_header(title).p_0().children(count.map(count_badge)))
}

fn goal_line(tab: &MultiplanTab, on: &Act) -> Div {
    let busy = tab.busy();
    let row = inline_row().debug_selector(|| MULTIPLAN_GOAL_SELECTOR.to_owned());
    if !tab.goal_editing {
        let label =
            tab.saved_goal().map_or_else(|| copy::MULTIPLAN_GOAL_ADD.to_owned(), str::to_owned);
        return row.child(button(
            ButtonKind::Ghost,
            MULTIPLAN_GOAL_OPEN_ID,
            label,
            press_if(!busy, tap(on, MultiplanAction::ToggleGoal)),
        ));
    }
    row.child(layout::flexible().child(text_input(
        MULTIPLAN_GOAL_ID,
        tab.goal(),
        copy::MULTIPLAN_GOAL_PLACEHOLDER,
        edit(on, MultiplanAction::EditGoal),
    )))
    .child(button(
        ButtonKind::Secondary,
        MULTIPLAN_GOAL_APPLY_ID,
        copy::MULTIPLAN_GOAL_ACTION,
        press_if(!busy && tab.goal_changed(), tap(on, MultiplanAction::ApplyGoal)),
    ))
    .child(button(
        ButtonKind::Ghost,
        MULTIPLAN_GOAL_CANCEL_ID,
        copy::CANCEL,
        press(tap(on, MultiplanAction::ToggleGoal)),
    ))
}

fn pointer_question(on: &Act) -> Div {
    let answer = |kind, id: &'static str, label: &'static str, show| {
        button(kind, id, label, press(tap(on, MultiplanAction::ShowPointer(show))))
    };
    section(copy::MULTIPLAN_POINTER_TITLE, None)
        .child(muted_text(copy::MULTIPLAN_POINTER_DETAIL))
        .child(
            inline_row()
                .child(answer(
                    ButtonKind::Primary,
                    MULTIPLAN_POINTER_SHOW_ID,
                    copy::MULTIPLAN_POINTER_SHOW,
                    true,
                ))
                .child(answer(
                    ButtonKind::Secondary,
                    MULTIPLAN_POINTER_HIDE_ID,
                    copy::MULTIPLAN_POINTER_HIDE,
                    false,
                )),
        )
}

fn presence_avatars(names: Vec<String>) -> Div {
    inline_row().gap_1().flex_none().children(names.into_iter().map(|name| {
        div()
            .id(prefixed_id(MULTIPLAN_PRESENCE_PREFIX, &name))
            .child(avatar(initials(&name), theme::MULTIPLAN_PRESENCE_AVATAR_PX))
            .hint(name)
    }))
}

fn programme_page(
    view: &MultiplanAnalysisView,
    tab: &MultiplanTab,
    handlers: &MultiplanHandlers<'_>,
    (revision, link_offer): (Option<AnyElement>, Option<AnyElement>),
    on_stack: Option<ClickHandler>,
) -> Div {
    let on = handlers.on_action;
    let editable = !tab.read_only();
    let frame = tab.motion_frame();
    let graph = match &frame {
        Some(frame) => frame,
        None => &view.graph,
    };
    let empty = view.graph.nodes().next().is_none() && editable;
    let editor = (tab.popover == Some(MultiplanPopover::Window))
        .then(|| window_editor(tab, on).into_any_element());
    let add = |kind| add_popover(kind, tab, handlers.nearby_search, on);
    let header = inline_row()
        .gap_3()
        .child(
            div()
                .min_w(px(theme::MULTIPLAN_TITLE_MIN_WIDTH_PX))
                .truncate()
                .child(heading(view.title.clone())),
        )
        .children(editable.then(|| programme_editor(tab, on)))
        .child(
            div()
                .flex_none()
                .debug_selector(|| MULTIPLAN_TOTALS_SELECTOR.to_owned())
                .child(muted_text(view.totals.clone())),
        )
        .child(presence_avatars(tab.presence.names()))
        .children(tab.presence.typing_line().map(|line| meta_text(line).flex_none()))
        .child(
            div()
                .flex_1()
                .min_w(px(theme::MULTIPLAN_GOAL_MIN_WIDTH_PX))
                .overflow_hidden()
                .children(editable.then(|| goal_line(tab, on)))
                .children(tab.shared_line().map(muted_text)),
        )
        .children(editable.then(|| {
            window_chip(
                tab,
                tap(on, MultiplanAction::Popover(MultiplanPopover::Window)),
                editor,
                dismiss(on),
            )
        }))
        .children((editable && !tab.composing() && !empty).then(|| add(ButtonKind::Secondary)))
        .children((editable && tab.has_provider_prs()).then(|| {
            offline_actions(
                MULTIPLAN_TAKE_OFFLINE_ID,
                MULTIPLAN_RELEASE_OFFLINE_ID,
                press_if(!tab.busy(), tap(on, MultiplanAction::TakeOffline)),
                press_if(!tab.busy(), tap(on, MultiplanAction::ReleaseOffline)),
            )
        }))
        .children(editable.then(|| {
            icon_button(
                MULTIPLAN_REFRESH_ID,
                IconName::RefreshCw,
                copy::MULTIPLAN_REFRESH_ACTION,
                IconButtonKind::Compact,
                press_if(
                    tab.approval().is_some_and(|status| status.can_refresh),
                    tap(on, MultiplanAction::Refresh),
                ),
            )
        }))
        .children(editable.then(|| {
            icon_button(
                MULTIPLAN_DELETE_ID,
                IconName::Trash,
                copy::MULTIPLAN_DELETE_ACTION,
                IconButtonKind::Compact,
                press_if(
                    !tab.busy() && !tab.has_active_builds(),
                    tap(on, MultiplanAction::AskDelete),
                ),
            )
        }))
        .children(link_offer);
    let confirmation = tab.deleting().then(|| {
        modal_around(discard_confirmation(
            MULTIPLAN_DELETE_CONFIRMATION,
            copy::MULTIPLAN_DELETE_TITLE,
            &view.title,
            copy::MULTIPLAN_DELETE_WARNING,
            copy::MULTIPLAN_DELETE_ACTION,
            tap(on, MultiplanAction::ConfirmDelete),
            tap(on, MultiplanAction::CancelDelete),
        ))
        .show()
    });
    let body = if empty {
        empty_programme(on_stack.map(|on_stack| {
            inline_row().child(add(ButtonKind::Primary)).child(stack_button(on_stack))
        }))
    } else {
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .gap_3()
            .child(lens_tabs(&view.graph, tab, on))
            .children(revision)
            .children(cycle_links(&view.graph.cycle, on))
            .child(dependencies(
                graph,
                tab,
                handlers.canvas_bounds,
                handlers.canvas_focus,
                handlers.on_canvas,
            ));
        let focused = focus_panel(&view.graph, tab, on);
        let queue = (!tab.is_shared()).then(|| work_queue(view, tab, on));
        let side =
            if focused.is_some() || !tab.queue_collapsed() && queue.is_some() {
                let column = v_flex().gap_3().children(focused).children(queue);
                Some(div().relative().flex_none().w(px(theme::MULTIPLAN_QUEUE_WIDTH_PX)).child(
                    div().absolute().inset_0().child(column.scroll_y(MULTIPLAN_SIDE_SCROLL_ID)),
                ))
            } else {
                queue
            };
        div().flex().flex_1().min_h_0().gap_3().child(page).children(side)
    };
    let question = tab.presence.unanswered().then(|| pointer_question(on));
    v_flex()
        .flex_1()
        .min_h_0()
        .gap_3()
        .child(header)
        .children(question)
        .children(confirmation)
        .child(body)
}

fn graph_node(node: &MultiplanGraphNodeView, tab: &MultiplanTab, rect: Rect, dimmed: bool) -> Div {
    let scale = tab.canvas.viewport().scale;
    let far = DetailLevel::from_zoom(scale) == DetailLevel::Far;
    let report = tab.plan_report(&node.id);
    let tone = if dimmed { BadgeTone::Neutral } else { node.pill.tone };
    let rank = node.rank.filter(|_| !far);
    let kind = copy::multiplan_card_key(&node.key, rank, tab.is_changed(&node.id));
    let blockers: Vec<&str> = node
        .waits_on
        .iter()
        .take(theme::MULTIPLAN_CARD_WAITS)
        .map(|(_, key)| key.as_str())
        .collect();
    let waits_on = (!blockers.is_empty())
        .then(|| copy::multiplan_waits_on(&blockers, node.waits_on.len() - blockers.len()));
    let facts = report.or_else(|| (!node.facts.is_empty()).then(|| node.facts.clone()));
    flow_node_card(&FlowNodeCard {
        selector: prefixed_id(MULTIPLAN_NODE_PREFIX, &node.id),
        kind: &kind,
        label: if far { &kind } else { &node.title },
        meta: waits_on.into_iter().chain(facts).collect::<Vec<_>>().join(copy::DOT_SEPARATOR),
        accent: tone.color(),
        bar: true,
        rect,
        selected: tab.graph_focus() == Some(node.id.as_str()),
        state: Some((tone, node.pill.label.as_str())),
        scale: if far { (scale * theme::MULTIPLAN_FAR_LABEL_RATIO).min(1.0) } else { scale },
        label_lines: theme::MULTIPLAN_LABEL_LINES,
        compact: far,
    })
}

fn focus_links(
    title: &'static str,
    prefix: &'static str,
    links: &[(String, String)],
    on: &Act,
) -> Option<Div> {
    let hidden = links.len().saturating_sub(theme::MULTIPLAN_FOCUS_LINKS);
    (!links.is_empty()).then(|| {
        layout::column(layout::COMPACT).child(section_caption(title, Some(links.len()))).child(
            inline_row()
                .flex_wrap()
                .children(links.iter().take(theme::MULTIPLAN_FOCUS_LINKS).map(|(id, key)| {
                    button(
                        ButtonKind::Ghost,
                        prefixed_id(prefix, id),
                        key.clone(),
                        press(tap(on, MultiplanAction::QueueFocus(id.clone()))),
                    )
                }))
                .children((hidden > 0).then(|| meta_text(copy::multiplan_more(hidden)))),
        )
    })
}

fn focus_panel(graph: &MultiplanGraphView, tab: &MultiplanTab, on: &Act) -> Option<Div> {
    let node = graph.node(tab.graph_focus()?)?;
    let card = tab.plan_card(&node.id).filter(|card| tab.approval_plan() != Some(card.id.as_str()));
    let report = tab.plan_report(&node.id);
    let open = |id: &'static str, label: &'static str, action: MultiplanAction| {
        secondary_button(id, label, tap(on, action))
    };
    let actions = tab.can_open(&node.id).then(|| {
        inline_row()
            .children(node.on_provider.then(|| {
                open(
                    MULTIPLAN_FOCUS_OPEN_ID,
                    copy::MULTIPLAN_FOCUS_OPEN,
                    MultiplanAction::QueueView(node.id.clone()),
                )
            }))
            .child(open(
                MULTIPLAN_FOCUS_DETAILS_ID,
                copy::MULTIPLAN_FOCUS_DETAILS,
                MultiplanAction::QueueDecide(node.id.clone()),
            ))
    });
    Some(
        surface(SurfaceVariant::Standard)
            .debug_selector(|| MULTIPLAN_FOCUS_SELECTOR.to_owned())
            .w(px(theme::MULTIPLAN_QUEUE_WIDTH_PX))
            .flex_none()
            .p_3()
            .gap_2()
            .child(
                panel_header(copy::MULTIPLAN_FOCUS_TITLE)
                    .p_0()
                    .child(badge(node.pill.label.clone(), node.pill.tone))
                    .child(icon_button(
                        MULTIPLAN_FOCUS_CLEAR_ID,
                        IconName::X,
                        copy::MULTIPLAN_FOCUS_CLEAR,
                        IconButtonKind::Compact,
                        press(tap(on, MultiplanAction::ClearFocus)),
                    )),
            )
            .child(meta_text(copy::multiplan_dotted(&node.key, &node.repository)))
            .child(div().child(SharedString::from(node.title.clone())))
            .children((!node.facts.is_empty()).then(|| muted_text(node.facts.clone())))
            .children(report.map(muted_text))
            .children(
                focus_links(
                    copy::MULTIPLAN_FOCUS_WAITS_ON,
                    MULTIPLAN_FOCUS_WAITS_PREFIX,
                    &node.waits_on,
                    on,
                )
                .filter(|_| card.is_none()),
            )
            .children(card.as_ref().map(|card| {
                let links = WaitLinks {
                    prefix: MULTIPLAN_FOCUS_WAITS_PREFIX,
                    open: MultiplanAction::QueueFocus,
                };
                card_editor(tab, card, &links, on)
            }))
            .children(tab.is_building(&node.id).then(|| muted_text(copy::MULTIPLAN_BUILDING)))
            .children(focus_links(
                copy::MULTIPLAN_UNBLOCKS,
                MULTIPLAN_FOCUS_UNBLOCKS_PREFIX,
                &node.unblocks,
                on,
            ))
            .children(actions)
            .child(meta_text(copy::MULTIPLAN_FOCUS_HINT)),
    )
}

fn legend(path_line: Option<&str>, reserve_minimap: bool) -> Div {
    let palette = theme::palette();
    let stroke = |width: f32, colour: u32| {
        div().w(px(width)).h(px(theme::CANVAS_EDGE_WIDTH_PX)).bg(rgb(colour))
    };
    let (dash, gap) = theme::MULTIPLAN_RELATES_DASH_PX;
    let dashed = layout::row(px(gap))
        .children((0..theme::MULTIPLAN_LEGEND_DASHES).map(|_| stroke(dash, palette.text_faint)));
    let entry = |swatch: Div, label: SharedString| {
        inline_row()
            .min_w_0()
            .child(swatch.flex_none())
            .child(meta_text(label).min_w_0().whitespace_normal())
    };
    let right = if reserve_minimap {
        MINIMAP_WIDTH_PX + MINIMAP_MARGIN_PX + theme::SPACE_16_PX
    } else {
        theme::SPACE_16_PX
    };
    opaque_surface(SurfaceVariant::Island)
        .absolute()
        .left(px(theme::SPACE_16_PX))
        .right(px(right))
        .bottom(px(theme::SPACE_16_PX))
        .p_2()
        .flex_row()
        .flex_wrap()
        .gap_3()
        .child(entry(
            stroke(theme::MULTIPLAN_LEGEND_SWATCH_PX, palette.text_faint),
            copy::MULTIPLAN_LEGEND_MUST.into(),
        ))
        .child(entry(dashed, copy::MULTIPLAN_LEGEND_RELATED.into()))
        .children(path_line.map(|line| {
            entry(stroke(theme::MULTIPLAN_LEGEND_SWATCH_PX, palette.accent), line.to_owned().into())
        }))
}

fn dependencies(
    view: &MultiplanGraphView,
    tab: &MultiplanTab,
    bounds: &CanvasBounds,
    focus_handle: &FocusHandle,
    on_canvas: &CanvasHandler,
) -> Div {
    let scene = view.scene();
    let viewport = tab.canvas.viewport();
    let detail = DetailLevel::from_zoom(viewport.scale);
    let lit = tab.lit(view);
    let cards = visible_cards(scene, viewport, |slot, rect| {
        let node = view.nodes().nth(slot)?;
        let dimmed = match &lit {
            Some(lit) => !lit.contains(&slot),
            None => node.done(),
        };
        let light = if dimmed {
            theme::MULTIPLAN_DIMMED_OPACITY
        } else {
            theme::MULTIPLAN_UNDIMMED_OPACITY
        };
        Some(graph_node(node, tab, rect, dimmed).opacity(view.node_opacity(slot)? * light))
    });
    let labels =
        (detail == DetailLevel::Near).then_some(EdgeLabels { obstacles: &[], strict: false });
    let light = match &lit {
        Some(chain) if tab.graph_focus().is_some() => CanvasLight::Chain(chain),
        Some(members) => CanvasLight::Members(members),
        None => CanvasLight::Even,
    };
    let body = canvas_layers(
        (viewport, viewport.zoom_percent()),
        scene,
        labels,
        cards,
        bounds,
        on_canvas,
        LayerFocus { fit_width: false, reset_zoom: true, lanes: true, light },
    )
    .child(legend(view.path_line.as_deref(), minimap_shown(viewport, scene)));
    div()
        .debug_selector(|| MULTIPLAN_GRAPH_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .gap_3()
        .children(
            lit.is_some_and(|lit| lit.is_empty()).then(|| muted_text(copy::MULTIPLAN_GRAPH_EMPTY)),
        )
        .child(
            framed_canvas(focus_handle, bounds, body, on_canvas)
                .min_w_0()
                .flex_1()
                .min_h(px(theme::MULTIPLAN_GRAPH_HEIGHT_PX)),
        )
}

fn queue_action(row: &MultiplanQueueRow) -> MultiplanAction {
    let id = row.id.clone();
    if row.decides { MultiplanAction::QueueDecide(id) } else { MultiplanAction::QueueView(id) }
}

fn work_queue(view: &MultiplanAnalysisView, tab: &MultiplanTab, on: &Act) -> Div {
    let toggle = |icon, label| {
        icon_button(
            MULTIPLAN_QUEUE_TOGGLE_ID,
            icon,
            label,
            IconButtonKind::Compact,
            press(tap(on, MultiplanAction::ToggleQueue)),
        )
    };
    if tab.queue_collapsed() {
        return div().child(toggle(IconName::PanelRightOpen, copy::MULTIPLAN_QUEUE_SHOW));
    }
    let queue = view.queue(tab.queue_query());
    let focus = tab.graph_focus();
    surface(SurfaceVariant::Standard)
        .debug_selector(|| MULTIPLAN_QUEUE_SELECTOR.to_owned())
        .w(px(theme::MULTIPLAN_QUEUE_WIDTH_PX))
        .flex_1()
        .min_h_0()
        .p_3()
        .gap_2()
        .child(
            panel_header(copy::MULTIPLAN_QUEUE_TITLE)
                .p_0()
                .child(meta_text(copy::multiplan_queue_count(queue.matching, queue.total)))
                .child(toggle(IconName::PanelRightClose, copy::MULTIPLAN_QUEUE_HIDE)),
        )
        .child(text_input(
            MULTIPLAN_QUEUE_SEARCH_ID,
            tab.queue_query(),
            copy::MULTIPLAN_QUEUE_SEARCH_PLACEHOLDER,
            edit(on, MultiplanAction::EditQueue),
        ))
        .children((queue.matching == 0).then(|| {
            muted_text(if tab.queue_query().is_empty() {
                copy::MULTIPLAN_QUEUE_EMPTY
            } else {
                copy::MULTIPLAN_NO_MATCH
            })
        }))
        .child(v_flex().flex_1().gap_3().scroll_y(MULTIPLAN_QUEUE_LIST_ID).children(
            queue.groups.into_iter().map(|group| {
                layout::column(layout::COMPACT)
                    .child(section_caption(&group.heading, Some(group.rows.len())))
                    .children(group.rows.iter().map(|row| {
                        queue_row(
                            row,
                            focus == Some(row.id.as_str()),
                            prefixed_id(MULTIPLAN_QUEUE_ROW_PREFIX, &row.id),
                            prefixed_id(MULTIPLAN_QUEUE_ACTION_PREFIX, &row.id),
                            tap(on, MultiplanAction::QueueFocus(row.id.clone())),
                            tap(on, queue_action(row)),
                        )
                    }))
            }),
        ))
}

fn lens_tabs(graph: &MultiplanGraphView, tab: &MultiplanTab, on: &Act) -> impl IntoElement + use<> {
    let fixed = [
        (MultiplanLens::All, copy::MULTIPLAN_LENS_ALL, None),
        (MultiplanLens::Next, copy::MULTIPLAN_LENS_NEXT, Some(BadgeTone::Teal)),
        (MultiplanLens::Running, copy::MULTIPLAN_LENS_RUNNING, Some(BadgeTone::Info)),
        (MultiplanLens::Blocked, copy::MULTIPLAN_LENS_BLOCKED, Some(BadgeTone::Warning)),
        (MultiplanLens::NeedsMe, copy::MULTIPLAN_LENS_NEEDS_ME, Some(BadgeTone::Accent)),
        (MultiplanLens::Failing, copy::MULTIPLAN_LENS_FAILING, Some(BadgeTone::Danger)),
        (MultiplanLens::CriticalPath, copy::MULTIPLAN_LENS_CRITICAL_PATH, None),
    ]
    .map(|(lens, label, tone)| (lens, label.to_owned(), None, tone));
    let repositories = tab
        .shown_repositories()
        .into_iter()
        .map(|label| (MultiplanLens::Repository(label.name.clone()), label.name, label.path, None));
    div().id(MULTIPLAN_LENS_ROW_ID).flex().flex_wrap().flex_none().h_auto().gap_2().children(
        fixed.into_iter().chain(repositories).map(|(lens, label, path, tone)| {
            let count = tone.zip(Some(graph.members(&lens).len())).filter(|(_, held)| *held > 0);
            button(
                if tab.lens == lens { ButtonKind::Secondary } else { ButtonKind::Ghost },
                prefixed_id(MULTIPLAN_LENS_PREFIX, &label),
                label,
                press(tap(on, MultiplanAction::Lens(lens))),
            )
            .flex_none()
            .gap_2()
            .children(
                count.map(|(tone, held)| count_pill(held.to_string(), CountStyle::Tone(tone))),
            )
            .when_some(path, |item, path| item.hint(copy::home_relative(path)))
        }),
    )
}

fn create_form(tab: &MultiplanTab, on: &Act) -> Div {
    let on_enter: ActionHandler<()> = {
        let on = Rc::clone(on);
        Rc::new(move |_, cx| on(MultiplanAction::Create, cx))
    };
    inline_row()
        .child(
            div().w(px(theme::MULTIPLAN_NAME_FIELD_WIDTH_PX)).child(
                text_input(
                    MULTIPLAN_TITLE_ID,
                    &tab.title,
                    copy::MULTIPLAN_NAME_PLACEHOLDER,
                    edit(on, MultiplanAction::EditTitle),
                )
                .on_enter_action(&on_enter, ()),
            ),
        )
        .child(button(
            if tab.analysis().is_some_and(|view| view.graph.nodes().next().is_some()) {
                ButtonKind::Secondary
            } else {
                ButtonKind::Primary
            },
            MULTIPLAN_CREATE_ID,
            copy::MULTIPLAN_ADD_PRS_ACTION,
            press_if(!tab.title.trim().is_empty() && !tab.busy(), tap(on, MultiplanAction::Create)),
        ))
        .child(stack_button(tap(on, MultiplanAction::StackOpen)))
}

fn stack_button(on_stack: ClickHandler) -> Stateful<Div> {
    secondary_button(MULTIPLAN_STACK_OPEN_ID, copy::MULTIPLAN_STACK_ACTION, on_stack)
}

fn empty_programme(actions: Option<Div>) -> Div {
    centred_empty_state(
        IconName::Layers,
        copy::MULTIPLAN_PROGRAMME_EMPTY,
        copy::MULTIPLAN_PROGRAMME_EMPTY_DETAIL,
        MULTIPLAN_EMPTY_SELECTOR,
    )
    .children(actions)
    .child(guide())
}

fn cycle_links(edges: &[[(String, String); 2]], on: &Act) -> Option<Div> {
    let pick = |prefix, (id, key): &(String, String)| {
        button(
            ButtonKind::Ghost,
            prefixed_id(prefix, id),
            key.clone(),
            press(tap(on, MultiplanAction::QueueDecide(id.clone()))),
        )
    };
    (!edges.is_empty()).then(|| {
        inline_row().flex_wrap().child(muted_text(copy::MULTIPLAN_CYCLE)).children(
            edges.iter().map(|[from, to]| {
                inline_row()
                    .child(pick(MULTIPLAN_CYCLE_FROM_PREFIX, from))
                    .child(muted_text(copy::SPACED_ARROW))
                    .child(pick(MULTIPLAN_CYCLE_TO_PREFIX, to))
            }),
        )
    })
}

fn guide() -> Div {
    layout::column(layout::NORMAL).children((1..).zip(copy::MULTIPLAN_GUIDE).map(
        |(number, (title, detail))| {
            inline_row()
                .child(step_circle(number))
                .child(v_flex().child(title).child(meta_text(detail)))
        },
    ))
}

fn stack_picker(tab: &MultiplanTab, on: &Act) -> Div {
    let repository = tab.stack_repository();
    let choices = tab.stack_choices();
    section(copy::MULTIPLAN_STACK_ACTION, Some(repository.paths.len().to_string()))
        .child(repository_chooser(repository, MultiplanAction::StackRepository, on))
        .children(
            choices
                .is_some_and(|stacks| stacks.is_empty())
                .then(|| muted_text(copy::MULTIPLAN_STACK_NO_STACKS)),
        )
        .children(choices.into_iter().flatten().map(|stack| {
            button(
                ButtonKind::Secondary,
                prefixed_id(MULTIPLAN_STACK_CHOICE_PREFIX, stack.id.as_str()),
                stack_label(stack),
                press_if(
                    !tab.busy(),
                    tap(on, MultiplanAction::StackPick(stack.id.as_str().to_owned())),
                ),
            )
        }))
        .child(button(
            ButtonKind::Ghost,
            MULTIPLAN_STACK_CANCEL_ID,
            copy::CANCEL,
            press(tap(on, MultiplanAction::StackCancel)),
        ))
}

fn window_editor(tab: &MultiplanTab, on: &Act) -> Div {
    let busy = tab.busy();
    let text_field = |field: WindowField, id: &'static str, placeholder: &'static str| {
        div().w(px(theme::MULTIPLAN_WINDOW_FIELD_WIDTH_PX)).child(text_input(
            id,
            tab.window_field(field),
            placeholder,
            edit(on, move |text| MultiplanAction::EditWindow(field, text)),
        ))
    };
    surface(SurfaceVariant::Standard)
        .p_3()
        .gap_2()
        .child(
            inline_row()
                .child(text_field(
                    WindowField::Start,
                    MULTIPLAN_WINDOW_START_ID,
                    copy::MULTIPLAN_WINDOW_START_PLACEHOLDER,
                ))
                .child(text_field(
                    WindowField::End,
                    MULTIPLAN_WINDOW_END_ID,
                    copy::MULTIPLAN_WINDOW_END_PLACEHOLDER,
                ))
                .child(text_field(
                    WindowField::Zone,
                    MULTIPLAN_WINDOW_ZONE_ID,
                    copy::MULTIPLAN_WINDOW_ZONE_PLACEHOLDER,
                )),
        )
        .child(inline_row().children((0_i32..).zip(copy::MULTIPLAN_WEEKDAYS).map(
            |(day, label)| {
                selectable_tab(
                    prefixed_id(MULTIPLAN_WINDOW_DAY_PREFIX, &day.to_string()),
                    label,
                    tab.window_day(day),
                    tap(on, MultiplanAction::WindowDay(day)),
                )
            },
        )))
        .child(
            inline_row()
                .child(toggle(
                    MULTIPLAN_WINDOW_ENABLED_ID,
                    tab.window_enabled(),
                    press_if(!busy, tap(on, MultiplanAction::WindowEnabled)),
                ))
                .child(muted_text(copy::MULTIPLAN_WINDOW_ENABLED)),
        )
        .child(muted_text(copy::MULTIPLAN_WINDOW_KEEP_OPEN))
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_WINDOW_APPLY_ID,
            copy::MULTIPLAN_WINDOW_ACTION,
            press_if(!busy && tab.window_ready(), tap(on, MultiplanAction::ApplyWindow)),
        ))
}

fn window_chip(
    tab: &MultiplanTab,
    on_open: ClickHandler,
    editor: Option<AnyElement>,
    on_dismiss: MouseDownHandler,
) -> Div {
    let chip = match tab.window() {
        Some(window) => secondary_button(
            MULTIPLAN_WINDOW_CHIP_ID,
            copy::multiplan_window(
                &window.local_start,
                window.local_end.as_deref(),
                &window.days,
                window.enabled,
            ),
            on_open,
        )
        .hint(window.zone.clone()),
        None => button(
            ButtonKind::Ghost,
            MULTIPLAN_WINDOW_CHIP_ID,
            copy::MULTIPLAN_SET_WINDOW,
            Some(on_open),
        ),
    };
    dropdown_host(
        MULTIPLAN_WINDOW_CHIP_ID,
        chip,
        editor,
        theme::MULTIPLAN_POPOVER_WIDTH_PX,
        DropdownAlign::Start,
        on_dismiss,
    )
    .debug_selector(|| MULTIPLAN_WINDOW_SELECTOR.to_owned())
}

fn search_field(search: &Entity<InputState>) -> Div {
    let state = search.clone();
    div()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            state.update(cx, |state, cx| state.focus(window, cx));
        })
        .child(input_field(search))
}

fn add_popover(kind: ButtonKind, tab: &MultiplanTab, search: &Entity<InputState>, on: &Act) -> Div {
    let rows = tab.nearby();
    let panel = (tab.popover == Some(MultiplanPopover::Add)).then(|| {
        surface(SurfaceVariant::Standard)
            .debug_selector(|| MULTIPLAN_NEARBY_SELECTOR.to_owned())
            .p_3()
            .gap_2()
            .child(search_field(search))
            .children((tab.nearby_loaded && rows.is_empty()).then(|| {
                muted_text(if tab.nearby_query_is_empty() {
                    copy::MULTIPLAN_NEARBY_EMPTY
                } else {
                    copy::MULTIPLAN_NO_MATCH
                })
            }))
            .child(
                layout::column(layout::NORMAL)
                    .max_h(px(theme::MULTIPLAN_NEARBY_MAX_HEIGHT_PX))
                    .scroll_y(MULTIPLAN_NEARBY_LIST_ID)
                    .children(rows.iter().map(|(pr, repository)| {
                        inline_row()
                            .id(prefixed_id(MULTIPLAN_NEARBY_ROW_PREFIX, &pr.id))
                            .child(toggle(
                                prefixed_id(MULTIPLAN_ADD_PREFIX, &pr.id),
                                tab.nearby_checked(&pr.id),
                                press_if(
                                    !tab.busy(),
                                    tap(on, MultiplanAction::ToggleNearby(pr.id.clone())),
                                ),
                            ))
                            .child(meta_text(pr.key.clone()))
                            .child(
                                layout::flexible()
                                    .truncate()
                                    .child(SharedString::from(pr.title.clone())),
                            )
                            .child(meta_text(repository.name.clone()).flex_none())
                            .when_some(repository.path.as_ref(), |row, path| {
                                row.hint(copy::home_relative(path))
                            })
                    })),
            )
            .child(button(
                ButtonKind::Secondary,
                MULTIPLAN_ADD_SELECTED_ID,
                copy::MULTIPLAN_ADD_SELECTED_ACTION,
                press_if(
                    !tab.busy() && tab.nearby_selected_count() > 0,
                    tap(on, MultiplanAction::AddSelected),
                ),
            ))
            .child(new_pr_form(tab, on))
            .into_any_element()
    });
    dropdown_host(
        MULTIPLAN_ADD_PRS_ID,
        button(
            kind,
            MULTIPLAN_ADD_PRS_ID,
            copy::MULTIPLAN_ADD_PRS_ACTION,
            press(tap(on, MultiplanAction::Popover(MultiplanPopover::Add))),
        ),
        panel,
        theme::MULTIPLAN_POPOVER_WIDTH_PX,
        DropdownAlign::Start,
        dismiss(on),
    )
}

pub fn multiplan(tab: &MultiplanTab, mut handlers: MultiplanHandlers<'_>) -> Div {
    let failed = if tab.current().is_some() {
        copy::MULTIPLAN_LOAD_FAILED
    } else {
        copy::MULTIPLAN_LIST_FAILED
    };
    let on = handlers.on_action;
    let slots = (handlers.revision.take(), handlers.link_offer.take());
    let composing = tab.composing();
    let page_stack = (!composing).then(|| tap(on, MultiplanAction::StackOpen));
    let body = match tab.load {
        MultiplanLoad::Idle => div(),
        MultiplanLoad::Failed => centred_empty_state(
            IconName::Layers,
            failed,
            copy::MULTIPLAN_FAILED_DETAIL,
            MULTIPLAN_EMPTY_SELECTOR,
        )
        .child(secondary_button(
            MULTIPLAN_RETRY_ID,
            copy::MULTIPLAN_RETRY_ACTION,
            tap(on, MultiplanAction::Retry),
        )),
        MultiplanLoad::Loading => layout::column(layout::NORMAL).children(
            (0..theme::MULTIPLAN_SKELETON_ROWS)
                .map(|_| skeleton_line(theme::MULTIPLAN_SKELETON_WIDTH_FRACTION)),
        ),
        MultiplanLoad::Loaded => v_flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .children(composing.then(|| {
                let form = create_form(tab, on);
                if tab.is_empty() {
                    centred_empty_state(
                        IconName::Layers,
                        copy::MULTIPLAN_EMPTY,
                        copy::MULTIPLAN_EMPTY_DETAIL,
                        MULTIPLAN_EMPTY_SELECTOR,
                    )
                    .child(form)
                    .child(guide())
                } else {
                    form
                }
            }))
            .children(tab.stack_pick_open().then(|| stack_picker(tab, on)))
            .children(
                tab.analysis().map(|view| programme_page(view, tab, &handlers, slots, page_stack)),
            ),
    };
    div()
        .debug_selector(|| MULTIPLAN_VIEW_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .gap_3()
        .child(body)
}

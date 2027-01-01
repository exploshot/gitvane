use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, MouseDownEvent, Role, SharedString, Stateful, div, px, rgb};
use gpui_base::v_flex;
use shared_types::commit_suggestion::CommitSuggestionHintKind;

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, SurfaceVariant, TextInput, TooltipExt,
    action_press, action_press_if, avatar, button, control, hinted_icon_button, icon, icon_button,
    info_hint, meta_text, muted_text, press_if, pressable, surface, text_action, toggle,
    underline_tab,
};
use crate::copy;
use crate::element_ids::*;
use crate::messages::ask_commit_identity;
use crate::model::{AskPhase, DockTab, RemoteRewriteNote, initials};
use crate::molecules::content_layout as layout;
use crate::molecules::{DropdownAlign, dropdown_host, icon_menu_row, option_row};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockAction {
    Tab(DockTab),
    Fold,
    Unfold,
    Amend,
    Retarget,
    ApplyPrefix,
    Split,
    Suggest(CommitSuggestionHintKind),
    CancelSuggestion,
    BringBack,
    UseOffer,
    DismissOffer,
    SuggestionSettings,
    Menu(&'static str),
    CloseMenu,
    PushAfter,
    SkipHooks,
    StashUntracked,
    ConfiguredAuthor,
    Commit,
    Stash,
}

pub struct CommitSuggestionState {
    pub disabled_reason: Option<SharedString>,
    pub show_settings_link: bool,
    pub phase: AskPhase,
    pub can_bring_back: bool,
    pub has_applied: bool,
    pub has_offer: bool,
    pub note: Option<(SharedString, SharedString)>,
}

pub struct DockFields {
    pub summary: TextInput,
    pub description: TextInput,
    pub step: Option<TextInput>,
    pub stash_message: TextInput,
}

pub struct CommitDock {
    pub height: f32,
    pub folded: bool,
    pub tab: DockTab,
    pub menu: Option<&'static str>,
    pub staged: usize,
    pub remaining: i64,
    pub committing: bool,
    pub jujutsu: bool,
    pub commits_edits: bool,
    pub amend: bool,
    pub amend_available: bool,
    pub amend_moved: bool,
    pub remote_warning: Option<RemoteRewriteNote>,
    pub unfinished: Option<SharedString>,
    pub prefix: Option<SharedString>,
    pub suggestion: CommitSuggestionState,
    pub split_available: bool,
    pub split_hint: SharedString,
    pub identity: Option<(SharedString, SharedString)>,
    pub author_chosen: bool,
    pub options: bool,
    pub push_after: bool,
    pub skip_hooks: bool,
    pub commit_blocked: bool,
    pub commit_hint: Option<SharedString>,
    pub stash_untracked: bool,
    pub stash_blocked: bool,
    pub stash_hint: Option<SharedString>,
}

pub fn commit_dock(fields: DockFields, props: &CommitDock, on: &ActionHandler<DockAction>) -> Div {
    let frame =
        surface(SurfaceVariant::Standard).debug_selector(|| COMPOSER_SELECTOR.to_owned()).min_w_0();
    if props.folded {
        return frame.flex_none().child(folded_row(props, on));
    }
    let DockFields { summary, description, step, stash_message } = fields;
    let body = match props.tab {
        DockTab::Commit => [
            message_box(summary, Some(counter(props.remaining)), Some(description), step)
                .child(notices(props, on))
                .into_any_element(),
            author_row(props, on).into_any_element(),
            commit_row(props, on).into_any_element(),
        ],
        DockTab::Stash => [
            filled_box(stash_message).into_any_element(),
            untracked_row(props, on).into_any_element(),
            stash_button(props, on).into_any_element(),
        ],
    };
    frame.h(px(props.height)).min_h(px(theme::COMMIT_DOCK_MIN_PX)).child(
        v_flex()
            .size_full()
            .min_h_0()
            .gap(px(theme::SPACE_8_PX))
            .px_3()
            .pb_3()
            .child(tab_row(props, on))
            .children(body),
    )
}

fn row() -> Div {
    layout::inline(px(theme::SPACE_4_PX)).h(px(theme::COMMIT_DOCK_ROW_PX)).flex_none().min_w_0()
}

fn fold_button(folded: bool, on: &ActionHandler<DockAction>) -> Stateful<Div> {
    let (glyph, label, action) = if folded {
        (IconName::ChevronUp, copy::COMPOSER_UNFOLD, DockAction::Unfold)
    } else {
        (IconName::ChevronDown, copy::COMPOSER_FOLD, DockAction::Fold)
    };
    icon_button(
        COMPOSER_FOLD_ID,
        glyph,
        label.as_str(),
        IconButtonKind::Compact,
        action_press(on, action),
    )
}

fn folded_row(props: &CommitDock, on: &ActionHandler<DockAction>) -> Stateful<Div> {
    let count = match props.staged {
        0 => SharedString::from(copy::COMPOSER_NOTHING_STAGED_LABEL),
        staged => SharedString::from(copy::dirty_staged_count(staged)),
    };
    let line = row()
        .px_3()
        .gap(px(theme::SPACE_8_PX))
        .child(muted_text(copy::COMMIT_CARD_COMMIT))
        .child(meta_text(count).flex_1().min_w_0())
        .child(fold_button(true, on));
    pressable(line, COMPOSER_FOLDED_ID, action_press(on, DockAction::Unfold))
        .debug_selector(|| COMPOSER_FOLDED_ID.to_owned())
}

fn tab(
    id: &'static str,
    label: ::texts::Text,
    tab: DockTab,
    shown: DockTab,
    on: &ActionHandler<DockAction>,
) -> Stateful<Div> {
    let body = underline_tab(div(), tab == shown).child(SharedString::from(label));
    pressable(body, id, action_press(on, DockAction::Tab(tab)))
        .debug_selector(move || id.to_owned())
}

fn tab_row(props: &CommitDock, on: &ActionHandler<DockAction>) -> Div {
    let tabs = row()
        .child(tab(
            COMPOSER_TAB_COMMIT_ID,
            copy::COMMIT_CARD_COMMIT,
            DockTab::Commit,
            props.tab,
            on,
        ))
        .child(tab(COMPOSER_TAB_STASH_ID, copy::COMPOSER_TAB_STASH, DockTab::Stash, props.tab, on))
        .child(div().flex_1());
    let tools = (props.tab == DockTab::Commit).then(|| {
        let (toggle, hint) = if props.jujutsu {
            (copy::COMPOSER_DESCRIBE_TOGGLE, copy::JUJUTSU_DESCRIBES)
        } else {
            (copy::COMPOSER_AMEND_TOGGLE, copy::COMPOSER_AMEND)
        };
        let kind = if props.amend { ButtonKind::Pressed } else { ButtonKind::Ghost };
        let amendable = !props.committing && (props.amend_available || props.amend);
        layout::inline(px(theme::SPACE_4_PX))
            .child(
                button(
                    kind,
                    COMPOSER_AMEND_ID,
                    toggle,
                    action_press_if(amendable, on, DockAction::Amend),
                )
                .hint(hint),
            )
            .child(hinted_icon_button(
                COMPOSER_SPLIT_ID,
                IconName::ListTree,
                copy::SPLIT_OPEN.as_str(),
                props.split_hint.clone(),
                IconButtonKind::Compact,
                action_press_if(props.split_available, on, DockAction::Split),
            ))
            .child(suggestion_button(props, on))
    });
    let staged_now = (props.commits_edits && props.tab == DockTab::Commit).then(|| {
        info_hint(LORE_STAGED_NOW_ID, copy::LORE_STAGED_NOW, &[copy::LORE_STAGED_NOW_ABOUT])
    });
    tabs.children(staged_now).children(tools).child(fold_button(false, on))
}

fn dismiss(
    on: &ActionHandler<DockAction>,
) -> impl Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static {
    let on = Rc::clone(on);
    move |_, _, cx| on(DockAction::CloseMenu, cx)
}

fn menu_entry(
    id: &'static str,
    label: ::texts::Text,
    checked: bool,
    on: &ActionHandler<DockAction>,
    action: DockAction,
) -> Stateful<Div> {
    let palette = theme::palette();
    let mark = if checked { palette.accent } else { palette.surface_raised };
    icon_menu_row(
        id,
        icon(IconName::Check, mark).when(!checked, |mark| mark.invisible()),
        label,
        false,
        action_press(on, action),
    )
}

fn suggestion_button(props: &CommitDock, on: &ActionHandler<DockAction>) -> Div {
    let state = &props.suggestion;
    if !matches!(state.phase, AskPhase::Idle) {
        return div().child(icon_button(
            COMMIT_SUGGEST_CANCEL_ID,
            IconName::X,
            copy::COMMON_CANCEL.as_str(),
            IconButtonKind::Compact,
            action_press(on, DockAction::CancelSuggestion),
        ));
    }
    let choices = state.has_applied || state.has_offer || state.can_bring_back;
    let usable = state.disabled_reason.is_none();
    let click = if choices {
        action_press(on, DockAction::Menu(COMMIT_SUGGEST_ID))
    } else if usable {
        action_press(on, DockAction::Suggest(CommitSuggestionHintKind::New))
    } else {
        action_press_if(state.show_settings_link, on, DockAction::SuggestionSettings)
    };
    let hint = state
        .disabled_reason
        .clone()
        .unwrap_or_else(|| SharedString::from(copy::COMMIT_SUGGESTION_BUTTON));
    let trigger = hinted_icon_button(
        COMMIT_SUGGEST_ID,
        IconName::Sparkles,
        copy::COMMIT_SUGGESTION_BUTTON.as_str(),
        hint,
        IconButtonKind::Compact,
        click,
    );
    let panel = (choices && props.menu == Some(COMMIT_SUGGEST_ID)).then(|| {
        let entry = |id, label, action| menu_entry(id, label, false, on, action);
        v_flex()
            .children(state.has_offer.then(|| {
                v_flex()
                    .child(entry(
                        COMMIT_SUGGEST_OFFER_USE_ID,
                        copy::COMMIT_SUGGESTION_OFFER_USE,
                        DockAction::UseOffer,
                    ))
                    .child(entry(
                        COMMIT_SUGGEST_OFFER_DISMISS_ID,
                        copy::COMMIT_SUGGESTION_OFFER_DISMISS,
                        DockAction::DismissOffer,
                    ))
            }))
            .children((usable && state.has_applied).then(|| {
                v_flex()
                    .child(entry(
                        COMMIT_SUGGEST_AGAIN_ID,
                        copy::COMMIT_SUGGESTION_AGAIN,
                        DockAction::Suggest(CommitSuggestionHintKind::Again),
                    ))
                    .child(entry(
                        COMMIT_SUGGEST_SHORTER_ID,
                        copy::COMMIT_SUGGESTION_SHORTER,
                        DockAction::Suggest(CommitSuggestionHintKind::Shorter),
                    ))
                    .child(entry(
                        COMMIT_SUGGEST_MORE_DETAIL_ID,
                        copy::COMMIT_SUGGESTION_MORE_DETAIL,
                        DockAction::Suggest(CommitSuggestionHintKind::MoreDetail),
                    ))
            }))
            .children((usable && !state.has_applied).then(|| {
                entry(
                    COMMIT_SUGGEST_AGAIN_ID,
                    copy::COMMIT_SUGGESTION_BUTTON,
                    DockAction::Suggest(CommitSuggestionHintKind::New),
                )
            }))
            .children(state.can_bring_back.then(|| {
                entry(
                    COMMIT_SUGGEST_BRING_BACK_ID,
                    copy::COMMIT_SUGGESTION_BRING_BACK,
                    DockAction::BringBack,
                )
            }))
            .children(state.show_settings_link.then(|| {
                entry(
                    COMMIT_SUGGEST_OFF_SETTINGS_ID,
                    copy::COMMON_SETTINGS,
                    DockAction::SuggestionSettings,
                )
            }))
            .into_any_element()
    });
    dropdown_host(
        COMMIT_SUGGEST_ID,
        trigger,
        panel,
        theme::COMMIT_DOCK_MENU_WIDTH_PX,
        DropdownAlign::End,
        dismiss(on),
    )
}

fn counter(remaining: i64) -> Div {
    let palette = theme::palette();
    let color = if remaining < 0 { palette.danger } else { palette.text_muted };
    meta_text(remaining.to_string()).flex_none().text_color(rgb(color))
}

fn box_frame() -> Div {
    let palette = theme::palette();
    v_flex()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .border_color(rgb(palette.control_border))
        .bg(rgb(palette.surface))
}

fn stretched(input: TextInput) -> Div {
    div().flex_1().min_h_0().child(input)
}

fn filled_box(input: TextInput) -> Div {
    box_frame().child(stretched(input))
}

fn message_box(
    summary: TextInput,
    count: Option<Div>,
    description: Option<TextInput>,
    step: Option<TextInput>,
) -> Div {
    let palette = theme::palette();
    if let Some(step) = step {
        return filled_box(step);
    }
    box_frame()
        .child(
            layout::inline(px(theme::SPACE_8_PX))
                .h(px(theme::COMMIT_DOCK_SUMMARY_PX))
                .flex_none()
                .pr(px(theme::SPACE_8_PX))
                .border_b_1()
                .border_color(rgb(palette.border))
                .child(layout::flexible().child(summary))
                .children(count),
        )
        .child(match description {
            Some(description) => stretched(description),
            None => div().flex_1(),
        })
}

fn notices(props: &CommitDock, on: &ActionHandler<DockAction>) -> Div {
    let action = |id, label: ::texts::Text, enabled, action| {
        text_action(id, label, action_press_if(enabled, on, action))
    };
    let idle = !props.committing;
    let warning = props.remote_warning.clone().filter(|_| props.amend).map(|note| {
        div()
            .id(COMPOSER_AMEND_WARNING_ID)
            .line_height(px(theme::REWRITE_WARNING_LINE_HEIGHT_PX))
            .line_clamp(theme::COMPOSER_AMEND_NOTE_LINES)
            .text_ellipsis()
            .hint(note.full)
            .child(muted_text(note.summary))
    });
    let state = &props.suggestion;
    let running = (!matches!(state.phase, AskPhase::Idle))
        .then(|| muted_text(copy::COMMIT_SUGGESTION_RUNNING));
    let note = state
        .note
        .clone()
        .map(|(summary, full)| meta_text(summary).truncate().id(COMMIT_SUGGEST_NOTE_ID).hint(full));
    let prefix = props.prefix.clone().map(|line| {
        layout::inline(px(theme::SPACE_8_PX))
            .justify_between()
            .child(muted_text(line).min_w_0())
            .child(action(
                COMPOSER_SUGGESTION_ID,
                copy::COMMON_APPLY,
                idle,
                DockAction::ApplyPrefix,
            ))
    });
    v_flex()
        .flex_none()
        .min_w_0()
        .px(px(theme::SPACE_8_PX))
        .children(warning)
        .children(props.amend_moved.then(|| {
            action(COMPOSER_RETARGET_ID, copy::COMPOSER_AMEND_RETARGET, idle, DockAction::Retarget)
        }))
        .children(running)
        .children(state.has_offer.then(|| muted_text(copy::COMMIT_SUGGESTION_OFFER_NOTICE)))
        .children(note)
        .children(prefix)
        .children(props.unfinished.clone().map(muted_text))
}

fn author_row(props: &CommitDock, on: &ActionHandler<DockAction>) -> Div {
    let palette = theme::palette();
    let link = |label: ::texts::Text| {
        text_action(
            COMPOSER_AUTHOR_TOGGLE_ID,
            label,
            press_if(!props.committing, |_, window, cx| ask_commit_identity(window, cx)),
        )
    };
    let frame = row().gap(px(theme::SPACE_8_PX));
    let configured = props.author_chosen.then(|| {
        text_action(
            COMPOSER_AUTHOR_RESET_ID,
            copy::COMPOSER_AUTHOR_RESET,
            action_press_if(!props.committing, on, DockAction::ConfiguredAuthor),
        )
    });
    match &props.identity {
        Some((name, email)) => frame
            .child(avatar(initials(name), theme::AVATAR_GRAPH_PX))
            .child(
                layout::inline(px(theme::SPACE_4_PX))
                    .flex_1()
                    .min_w_0()
                    .child(meta_text(name.clone()).text_color(rgb(palette.text)))
                    .child(meta_text(email.clone()).min_w_0().truncate()),
            )
            .children(configured)
            .child(link(copy::COMMON_CHANGE)),
        None => frame
            .child(icon(IconName::TriangleAlert, palette.warning))
            .child(
                meta_text(copy::COMPOSER_IDENTITY_ABSENT)
                    .flex_1()
                    .min_w_0()
                    .text_color(rgb(palette.warning)),
            )
            .child(link(copy::COMPOSER_IDENTITY_ENTER)),
    }
}

fn wide_button(
    id: &'static str,
    label: SharedString,
    blocked: bool,
    hint: Option<SharedString>,
    on_click: Option<crate::atoms::ClickHandler>,
) -> Stateful<Div> {
    let kind = if blocked { ButtonKind::Secondary } else { ButtonKind::Primary };
    button(kind, id, label, on_click.filter(|_| !blocked))
        .h(px(theme::COMMIT_DOCK_BUTTON_PX))
        .flex_1()
        .min_w_0()
        .when_some(hint, |button, hint| button.hint(hint))
}

fn commit_row(props: &CommitDock, on: &ActionHandler<DockAction>) -> Div {
    let label = match (props.committing, props.amend, props.staged) {
        _ if props.unfinished.is_some() => SharedString::from(copy::COMMON_CONTINUE),
        (true, _, _) => SharedString::from(copy::COMPOSER_COMMITTING),
        (false, true, _) if props.jujutsu => SharedString::from(copy::COMPOSER_DESCRIBE),
        (false, true, _) => SharedString::from(copy::COMPOSER_AMEND),
        (false, false, 0) => SharedString::from(copy::COMPOSER_NOTHING_STAGED_LABEL),
        (false, false, staged) if props.push_after => {
            SharedString::from(copy::composer_commit_push_files(staged))
        }
        (false, false, staged) => SharedString::from(copy::composer_commit_files(staged)),
    };
    let main = wide_button(
        COMPOSER_COMMIT_ID,
        label,
        props.commit_blocked,
        props.commit_hint.clone(),
        action_press(on, DockAction::Commit),
    );
    let row = div().flex().flex_none().gap(px(theme::PANEL_BORDER_PX));
    if !props.options {
        return row.child(main);
    }
    let palette = theme::palette();
    let more = control(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(theme::COMMIT_DOCK_MORE_PX))
            .h(px(theme::COMMIT_DOCK_BUTTON_PX))
            .rounded_r(px(theme::RADIUS_XL_PX))
            .bg(rgb(if props.commit_blocked { palette.surface_raised } else { palette.accent }))
            .child(icon(
                IconName::ChevronDown,
                if props.commit_blocked { palette.text_muted } else { palette.on_accent },
            )),
        COMPOSER_OPTIONS_ID,
        Role::Button,
        copy::COMPOSER_OPTIONS.as_str(),
        action_press(on, DockAction::Menu(COMPOSER_OPTIONS_ID)),
    )
    .debug_selector(|| COMPOSER_OPTIONS_ID.to_owned());
    let panel = (props.menu == Some(COMPOSER_OPTIONS_ID)).then(|| {
        v_flex()
            .child(menu_entry(
                COMPOSER_PUSH_AFTER_ID,
                copy::COMPOSER_PUSH_AFTER,
                props.push_after,
                on,
                DockAction::PushAfter,
            ))
            .child(menu_entry(
                COMPOSER_SKIP_HOOKS_ID,
                copy::COMPOSER_SKIP_HOOKS,
                props.skip_hooks,
                on,
                DockAction::SkipHooks,
            ))
            .into_any_element()
    });
    row.child(main.rounded_r_none()).child(dropdown_host(
        COMPOSER_OPTIONS_ID,
        more,
        panel,
        theme::COMMIT_DOCK_MENU_WIDTH_PX,
        DropdownAlign::EndAbove,
        dismiss(on),
    ))
}

fn untracked_row(props: &CommitDock, on: &ActionHandler<DockAction>) -> Div {
    row().child(option_row(
        copy::STASH_INCLUDE_UNTRACKED,
        toggle(
            COMPOSER_STASH_UNTRACKED_ID,
            props.stash_untracked,
            action_press(on, DockAction::StashUntracked),
        ),
    ))
}

fn stash_button(props: &CommitDock, on: &ActionHandler<DockAction>) -> Div {
    div().flex().flex_none().child(wide_button(
        COMPOSER_STASH_ID,
        SharedString::from(copy::ACTION_STASH_CHANGES),
        props.stash_blocked,
        props.stash_hint.clone(),
        action_press(on, DockAction::Stash),
    ))
}

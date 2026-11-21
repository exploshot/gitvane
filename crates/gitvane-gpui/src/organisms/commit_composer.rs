use gpui::prelude::*;
use std::rc::Rc;

use gpui::{App, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{
    ButtonKind, ClickHandler, IconName, IconSize, SurfaceVariant, button, chevron_action,
    muted_text, surface, text_action, toggle,
};
use crate::copy;
use crate::element_ids::{
    COMPOSER_AMEND_ID, COMPOSER_AUTHOR_TOGGLE_ID, COMPOSER_COMMIT_ID, COMPOSER_OPTIONS_ID,
    COMPOSER_PUSH_AFTER_ID, COMPOSER_RETARGET_ID, COMPOSER_SELECTOR, COMPOSER_SKIP_HOOKS_ID,
    COMPOSER_STASH_ID, COMPOSER_SUGGESTION_ID, COMPOSER_TAB_COMMIT_ID, COMPOSER_TAB_STASH_ID,
};
use crate::model::{AmendState, ComposerTab};
use crate::molecules::{option_row, selectable_tab};
use crate::theme;

pub struct CommitComposer {
    pub tab: ComposerTab,
    pub amend: bool,
    pub amend_state: AmendState,
    pub staged: usize,
    pub committing: bool,
    pub commit_blocked: bool,
    pub stash_blocked: bool,
    pub amend_available: bool,
    pub author_editing: bool,
    pub identity: Option<SharedString>,
    pub suggestion: Option<SharedString>,
    pub options_open: bool,
    pub push_after: bool,
    pub skip_hooks: bool,
    pub remaining: i64,
}

pub struct AuthorFields {
    pub name: Stateful<Div>,
    pub email: Stateful<Div>,
}

pub type TabHandler = Rc<dyn Fn(ComposerTab, &mut Window, &mut App)>;

pub struct ComposerHandlers {
    pub on_tab: TabHandler,
    pub on_options: ClickHandler,
    pub on_push_after: ClickHandler,
    pub on_skip_hooks: ClickHandler,
    pub on_author: ClickHandler,
    pub on_amend: ClickHandler,
    pub on_retarget: ClickHandler,
    pub on_suggestion: ClickHandler,
    pub on_commit: ClickHandler,
    pub on_stash: ClickHandler,
}

const COMPOSER_TABS: [(&str, &str, ComposerTab); 2] = [
    (COMPOSER_TAB_COMMIT_ID, copy::COMPOSER_TAB_COMMIT, ComposerTab::Commit),
    (COMPOSER_TAB_STASH_ID, copy::COMPOSER_TAB_STASH, ComposerTab::Stash),
];

fn message_box(summary: Stateful<Div>, description: Stateful<Div>, counter: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .border_color(rgb(theme::palette().control_border))
        .bg(rgb(theme::palette().surface_sunken))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .pr_3()
                .child(div().flex_1().min_w_0().child(summary))
                .child(counter),
        )
        .child(description)
}

fn primary_action(
    id: &'static str,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: ClickHandler,
) -> Stateful<Div> {
    button(ButtonKind::Primary, id, label, enabled, move |event, window, cx| {
        on_click(event, window, cx)
    })
    .justify_center()
}

fn toggle_row(
    id: &'static str,
    label: &'static str,
    on: bool,
    enabled: bool,
    on_click: ClickHandler,
) -> Div {
    option_row(label, toggle(id, on, enabled, move |event, window, cx| on_click(event, window, cx)))
}

pub fn commit_composer(
    summary: Stateful<Div>,
    description: Stateful<Div>,
    author: AuthorFields,
    props: &CommitComposer,
    handlers: ComposerHandlers,
) -> Div {
    let ComposerHandlers {
        on_tab,
        on_options,
        on_push_after,
        on_skip_hooks,
        on_author,
        on_amend,
        on_retarget,
        on_suggestion,
        on_commit,
        on_stash,
    } = handlers;
    let palette = theme::palette();
    let counter_color = if props.remaining < 0 { palette.danger } else { palette.text_muted };
    let counter = div()
        .flex_none()
        .text_sm()
        .text_color(rgb(counter_color))
        .child(SharedString::from(props.remaining.to_string()));
    let tabs = div().flex().items_center().gap_1().px_3().py_2().children(
        COMPOSER_TABS.into_iter().map(|(id, label, tab)| {
            let on_tab = Rc::clone(&on_tab);
            selectable_tab(id.into(), label, props.tab == tab, move |_, window, cx| {
                on_tab(tab, window, cx)
            })
        }),
    );
    let body = match props.tab {
        ComposerTab::Stash => {
            div().flex().flex_col().gap_2().child(message_box(summary, description, div())).child(
                primary_action(
                    COMPOSER_STASH_ID,
                    copy::COMPOSER_STASH_ACTION,
                    !props.stash_blocked,
                    on_stash,
                ),
            )
        }
        ComposerTab::Commit => {
            let author_label = if props.author_editing {
                copy::COMPOSER_AUTHOR_RESET
            } else {
                copy::COMPOSER_AUTHOR_EDIT
            };
            let commit_label = match (props.committing, props.amend, props.staged) {
                (true, _, _) => SharedString::from(copy::COMPOSER_COMMITTING),
                (false, true, _) => SharedString::from(copy::COMPOSER_AMEND),
                (false, false, 0) => SharedString::from(copy::COMPOSER_STAGE_TO_COMMIT),
                (false, false, staged) => SharedString::from(copy::composer_commit_label(staged)),
            };
            let options =
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(chevron_action(
                        COMPOSER_OPTIONS_ID,
                        copy::COMPOSER_OPTIONS,
                        (
                            if props.options_open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            },
                            IconSize::Tiny,
                            false,
                        ),
                        true,
                        move |event, window, cx| on_options(event, window, cx),
                    ))
                    .children(props.options_open.then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(toggle_row(
                                COMPOSER_PUSH_AFTER_ID,
                                copy::COMPOSER_PUSH_AFTER,
                                props.push_after,
                                !props.committing,
                                on_push_after,
                            ))
                            .child(toggle_row(
                                COMPOSER_SKIP_HOOKS_ID,
                                copy::COMPOSER_SKIP_HOOKS,
                                props.skip_hooks,
                                !props.committing,
                                on_skip_hooks,
                            ))
                            .children(
                                props
                                    .identity
                                    .clone()
                                    .filter(|_| !props.author_editing)
                                    .map(muted_text),
                            )
                            .children(props.author_editing.then(|| {
                                div().flex().gap_2().child(author.name).child(author.email)
                            }))
                            .child(text_action(
                                COMPOSER_AUTHOR_TOGGLE_ID,
                                author_label,
                                !props.committing,
                                move |event, window, cx| on_author(event, window, cx),
                            ))
                    }));
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(toggle_row(
                    COMPOSER_AMEND_ID,
                    copy::COMPOSER_AMEND,
                    props.amend,
                    !props.committing && (props.amend_available || props.amend),
                    on_amend,
                ))
                .child(message_box(summary, description, counter))
                .children((props.amend_state == AmendState::Moved).then(|| {
                    text_action(
                        COMPOSER_RETARGET_ID,
                        copy::COMPOSER_AMEND_RETARGET,
                        !props.committing,
                        move |event, window, cx| on_retarget(event, window, cx),
                    )
                }))
                .children(props.suggestion.clone().map(|line| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(muted_text(line).min_w_0())
                        .child(div().flex_shrink_0().child(text_action(
                            COMPOSER_SUGGESTION_ID,
                            copy::COMPOSER_SUGGESTION_APPLY,
                            !props.committing,
                            move |event, window, cx| on_suggestion(event, window, cx),
                        )))
                }))
                .child(options)
                .child(primary_action(
                    COMPOSER_COMMIT_ID,
                    commit_label,
                    !props.commit_blocked,
                    on_commit,
                ))
        }
    };
    surface(SurfaceVariant::Standard)
        .debug_selector(|| COMPOSER_SELECTOR.to_owned())
        .flex_none()
        .child(tabs)
        .child(div().flex().flex_col().min_w_0().px_3().pb_3().child(body))
}

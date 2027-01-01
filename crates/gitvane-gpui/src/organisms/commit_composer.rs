use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};
use texts::Caption;

use crate::atoms::{
    ButtonKind, ClickHandler, IconName, IconSize, ScrollRegion, SurfaceVariant, TextInput,
    TooltipExt, button, chevron_action, clamped_text, meta_text, muted_text, press, press_if,
    surface, text_action, toggle,
};
use crate::copy;
use crate::element_ids::{
    COMMIT_SUGGEST_AGAIN_ID, COMMIT_SUGGEST_BRING_BACK_ID, COMMIT_SUGGEST_CANCEL_ID,
    COMMIT_SUGGEST_ID, COMMIT_SUGGEST_MORE_DETAIL_ID, COMMIT_SUGGEST_NOTE_ID,
    COMMIT_SUGGEST_OFF_SETTINGS_ID, COMMIT_SUGGEST_OFFER_DISMISS_ID, COMMIT_SUGGEST_OFFER_USE_ID,
    COMMIT_SUGGEST_REASON_ID, COMMIT_SUGGEST_SHORTER_ID, COMPOSER_AMEND_ID,
    COMPOSER_AMEND_WARNING_ID, COMPOSER_AUTHOR_TOGGLE_ID, COMPOSER_COMMIT_ID,
    COMPOSER_IDENTITY_SETTINGS_ID, COMPOSER_OPTIONS_ID, COMPOSER_PUSH_AFTER_ID,
    COMPOSER_RETARGET_ID, COMPOSER_SCROLL_ID, COMPOSER_SELECTOR, COMPOSER_SKIP_HOOKS_ID,
    COMPOSER_SPLIT_ID, COMPOSER_SUGGESTION_ID,
};
use crate::messages::OpenCommitIdentitySettings;
use crate::model::{AmendState, AskPhase, RemoteRewriteNote};
use crate::molecules::option_row;
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub struct CommitSuggestionState {
    pub disabled_reason: Option<SharedString>,
    pub show_settings_link: bool,
    pub phase: AskPhase,
    pub can_bring_back: bool,
    pub has_applied: bool,
    pub has_offer: bool,
    pub note: Option<(SharedString, SharedString)>,
}

pub struct CommitSuggestionHandlers {
    pub on_suggest: ClickHandler,
    pub on_cancel: ClickHandler,
    pub on_again: ClickHandler,
    pub on_shorter: ClickHandler,
    pub on_more_detail: ClickHandler,
    pub on_bring_back: ClickHandler,
    pub on_offer_use: ClickHandler,
    pub on_offer_dismiss: ClickHandler,
    pub on_off_settings: ClickHandler,
}

fn suggestion_row(state: &CommitSuggestionState, handlers: CommitSuggestionHandlers) -> Div {
    let CommitSuggestionHandlers {
        on_suggest,
        on_cancel,
        on_again,
        on_shorter,
        on_more_detail,
        on_bring_back,
        on_offer_use,
        on_offer_dismiss,
        on_off_settings,
    } = handlers;
    let row = layout::inline(px(theme::SPACE_8_PX))
        .h(px(theme::COMMIT_SUGGESTION_ROW_HEIGHT_PX))
        .flex_shrink_0();
    if !matches!(state.phase, AskPhase::Idle) {
        return row.child(muted_text(copy::COMMIT_SUGGESTION_RUNNING)).child(text_action(
            COMMIT_SUGGEST_CANCEL_ID,
            copy::COMMON_CANCEL,
            press(move |event, window, cx| on_cancel(event, window, cx)),
        ));
    }
    if state.has_offer {
        return row
            .child(muted_text(copy::COMMIT_SUGGESTION_OFFER_NOTICE).flex_1().min_w_0())
            .child(text_action(
                COMMIT_SUGGEST_OFFER_USE_ID,
                copy::COMMIT_SUGGESTION_OFFER_USE,
                press(move |event, window, cx| on_offer_use(event, window, cx)),
            ))
            .child(text_action(
                COMMIT_SUGGEST_OFFER_DISMISS_ID,
                copy::COMMIT_SUGGESTION_OFFER_DISMISS,
                press(move |event, window, cx| on_offer_dismiss(event, window, cx)),
            ));
    }
    if let Some(reason) = &state.disabled_reason {
        let shown = clamped_text(
            COMMIT_SUGGEST_REASON_ID,
            reason.clone(),
            theme::COMMIT_SUGGESTION_REASON_LINES,
        )
        .type_primary()
        .line_height(px(theme::COMMIT_SUGGESTION_LINE_HEIGHT_PX))
        .text_color(rgb(theme::palette().text_muted));
        return row
            .child(shown)
            .when(state.show_settings_link, |row| {
                row.child(text_action(
                    COMMIT_SUGGEST_OFF_SETTINGS_ID,
                    copy::COMMON_SETTINGS,
                    press(move |event, window, cx| on_off_settings(event, window, cx)),
                ))
            })
            .when(state.can_bring_back, |row| row.child(bring_back_action(on_bring_back)));
    }
    row.when(!state.has_applied, |row| {
        row.child(button(
            ButtonKind::Secondary,
            COMMIT_SUGGEST_ID,
            copy::COMMIT_SUGGESTION_BUTTON,
            press(move |event, window, cx| on_suggest(event, window, cx)),
        ))
    })
    .when(state.has_applied, |row| {
        row.child(text_action(
            COMMIT_SUGGEST_AGAIN_ID,
            copy::COMMIT_SUGGESTION_AGAIN,
            press(move |event, window, cx| on_again(event, window, cx)),
        ))
        .child(text_action(
            COMMIT_SUGGEST_SHORTER_ID,
            copy::COMMIT_SUGGESTION_SHORTER,
            press(move |event, window, cx| on_shorter(event, window, cx)),
        ))
        .child(text_action(
            COMMIT_SUGGEST_MORE_DETAIL_ID,
            copy::COMMIT_SUGGESTION_MORE_DETAIL,
            press(move |event, window, cx| on_more_detail(event, window, cx)),
        ))
    })
    .when(state.can_bring_back, |row| row.child(bring_back_action(on_bring_back)))
}

fn bring_back_action(on_bring_back: ClickHandler) -> impl IntoElement {
    text_action(
        COMMIT_SUGGEST_BRING_BACK_ID,
        copy::COMMIT_SUGGESTION_BRING_BACK,
        press(move |event, window, cx| on_bring_back(event, window, cx)),
    )
}

fn suggestion_note(note: Option<(SharedString, SharedString)>) -> Div {
    div().h(px(theme::COMMIT_SUGGESTION_NOTE_HEIGHT_PX)).flex_shrink_0().min_w_0().children(
        note.map(|(summary, full)| {
            meta_text(summary).truncate().id(COMMIT_SUGGEST_NOTE_ID).hint(full)
        }),
    )
}

pub struct CommitComposer {
    pub amend: bool,
    pub remote_warning: Option<RemoteRewriteNote>,
    pub amend_state: AmendState,
    pub staged: usize,
    pub committing: bool,
    pub commit_blocked: bool,
    pub refusal: Option<&'static str>,
    pub unfinished: Option<SharedString>,
    pub identity_absent: bool,
    pub split_available: bool,
    pub split_blocked: Option<&'static str>,
    pub amend_available: bool,
    pub author_editing: bool,
    pub identity: Option<SharedString>,
    pub suggestion: Option<SharedString>,
    pub ai_suggestion: CommitSuggestionState,
    pub options_open: bool,
    pub push_after: bool,
    pub skip_hooks: bool,
    pub remaining: i64,
}

pub struct AuthorFields {
    pub name: TextInput,
    pub email: TextInput,
}

pub struct ComposerHandlers {
    pub on_options: ClickHandler,
    pub on_push_after: ClickHandler,
    pub on_skip_hooks: ClickHandler,
    pub on_author: ClickHandler,
    pub on_amend: ClickHandler,
    pub on_retarget: ClickHandler,
    pub on_suggestion: ClickHandler,
    pub ai_suggestion: CommitSuggestionHandlers,
    pub on_commit: ClickHandler,
    pub on_split: ClickHandler,
}

fn message_box(summary: TextInput, description: TextInput, counter: Div) -> Div {
    let palette = theme::palette();
    v_flex()
        .min_w_0()
        .gap(px(theme::SPACE_8_PX))
        .child(
            layout::inline(px(theme::SPACE_8_PX))
                .pr(px(theme::SPACE_8_PX))
                .rounded(px(theme::RADIUS_MD_PX))
                .border_1()
                .border_color(rgb(palette.control_border))
                .bg(rgb(palette.surface))
                .child(layout::flexible().child(summary))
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
    button(
        ButtonKind::Primary,
        id,
        label,
        press_if(enabled, move |event, window, cx| on_click(event, window, cx)),
    )
    .justify_center()
}

fn toggle_row(
    id: &'static str,
    label: impl Into<Caption>,
    on: bool,
    enabled: bool,
    on_click: ClickHandler,
) -> Div {
    let label: Caption = label.into();
    option_row(
        label,
        toggle(id, on, press_if(enabled, move |event, window, cx| on_click(event, window, cx)))
            .debug_selector(move || id.to_owned()),
    )
}

pub fn commit_composer(
    summary: TextInput,
    description: TextInput,
    step: Option<TextInput>,
    author: AuthorFields,
    props: &CommitComposer,
    handlers: ComposerHandlers,
) -> Div {
    let ComposerHandlers {
        on_options,
        on_push_after,
        on_skip_hooks,
        on_author,
        on_amend,
        on_retarget,
        on_suggestion,
        ai_suggestion: ai_suggestion_handlers,
        on_commit,
        on_split,
    } = handlers;
    let palette = theme::palette();
    let counter_color = if props.remaining < 0 { palette.danger } else { palette.text_muted };
    let counter = div()
        .flex_none()
        .type_secondary()
        .text_color(rgb(counter_color))
        .child(SharedString::from(props.remaining.to_string()));
    let body = {
        let author_label = if props.author_editing {
            copy::COMPOSER_AUTHOR_RESET
        } else {
            copy::COMPOSER_AUTHOR_EDIT
        };
        let commit_label = match (props.committing, props.amend, props.staged) {
            _ if props.unfinished.is_some() => SharedString::from(copy::COMMON_CONTINUE),
            (true, _, _) => SharedString::from(copy::COMPOSER_COMMITTING),
            (false, true, _) => SharedString::from(copy::COMPOSER_AMEND),
            (false, false, 0) => SharedString::from(copy::COMPOSER_STAGE_TO_COMMIT),
            (false, false, staged) => SharedString::from(copy::composer_commit_label(staged)),
        };
        let author_fields = (props.identity_absent || props.author_editing)
            .then(|| layout::row(px(theme::SPACE_8_PX)).child(author.name).child(author.email));
        let (needed_fields, chosen_fields) =
            if props.identity_absent { (author_fields, None) } else { (None, author_fields) };
        let options = layout::column(px(theme::SPACE_8_PX))
            .child(
                chevron_action(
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
                    press(move |event, window, cx| on_options(event, window, cx)),
                )
                .debug_selector(|| COMPOSER_OPTIONS_ID.to_owned()),
            )
            .children(props.options_open.then(|| {
                layout::column(px(theme::SPACE_8_PX))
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
                        props.identity.clone().filter(|_| !props.author_editing).map(muted_text),
                    )
                    .children(chosen_fields)
                    .children((!props.identity_absent).then(|| {
                        text_action(
                            COMPOSER_AUTHOR_TOGGLE_ID,
                            author_label,
                            press_if(!props.committing, move |event, window, cx| {
                                on_author(event, window, cx)
                            }),
                        )
                    }))
            }));
        layout::column(px(theme::SPACE_8_PX))
            .children(props.amend.then(|| {
                div().h(px(theme::COMPOSER_AMEND_NOTE_HEIGHT_PX)).flex_shrink_0().children(
                    props.remote_warning.clone().map(|note| {
                        div()
                            .id(COMPOSER_AMEND_WARNING_ID)
                            .min_w_0()
                            .line_height(px(theme::REWRITE_WARNING_LINE_HEIGHT_PX))
                            .line_clamp(theme::COMPOSER_AMEND_NOTE_LINES)
                            .text_ellipsis()
                            .hint(note.full)
                            .child(muted_text(note.summary))
                    }),
                )
            }))
            .child(toggle_row(
                COMPOSER_AMEND_ID,
                copy::COMPOSER_AMEND,
                props.amend,
                !props.committing && (props.amend_available || props.amend),
                on_amend,
            ))
            .child(match step {
                Some(step) => step.into_any_element(),
                None => message_box(summary, description, counter).into_any_element(),
            })
            .children((props.amend_state == AmendState::Moved).then(|| {
                text_action(
                    COMPOSER_RETARGET_ID,
                    copy::COMPOSER_AMEND_RETARGET,
                    press_if(!props.committing, move |event, window, cx| {
                        on_retarget(event, window, cx)
                    }),
                )
            }))
            .children(props.suggestion.clone().map(|line| {
                layout::inline(px(theme::SPACE_8_PX))
                    .justify_between()
                    .child(muted_text(line).min_w_0())
                    .child(div().flex_shrink_0().child(text_action(
                        COMPOSER_SUGGESTION_ID,
                        copy::COMMON_APPLY,
                        press_if(!props.committing, move |event, window, cx| {
                            on_suggestion(event, window, cx)
                        }),
                    )))
            }))
            .child(
                v_flex()
                    .min_w_0()
                    .flex_shrink_0()
                    .child(suggestion_row(&props.ai_suggestion, ai_suggestion_handlers))
                    .child(suggestion_note(props.ai_suggestion.note.clone())),
            )
            .child(options)
            .children(needed_fields)
            .children(props.identity_absent.then(|| muted_text(copy::COMPOSER_IDENTITY_MISSING)))
            .children(props.identity_absent.then(|| {
                text_action(
                    COMPOSER_IDENTITY_SETTINGS_ID,
                    copy::COMMON_OPEN_IDENTITY_SETTINGS,
                    press(|_, window, cx| {
                        window.dispatch_action(Box::new(OpenCommitIdentitySettings), cx)
                    }),
                )
            }))
            .children(props.unfinished.clone().map(muted_text))
            .child(
                primary_action(COMPOSER_COMMIT_ID, commit_label, !props.commit_blocked, on_commit)
                    .when_some(props.refusal, |button, reason| button.hint(reason)),
            )
            .children(props.split_available.then(|| {
                text_action(
                    COMPOSER_SPLIT_ID,
                    copy::SPLIT_OPEN,
                    press(move |event, window, cx| on_split(event, window, cx)),
                )
                .debug_selector(|| COMPOSER_SPLIT_ID.to_owned())
            }))
            .children(props.split_blocked.map(muted_text))
    };
    surface(SurfaceVariant::Standard)
        .debug_selector(|| COMPOSER_SELECTOR.to_owned())
        .min_h_0()
        .child(
            v_flex().min_w_0().px_3().pb_3().child(body).min_h_0().scroll_y_fit(COMPOSER_SCROLL_ID),
        )
}

use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::{
    ClickHandler, SurfaceVariant, action_button, muted_text, surface, text_action, toggle,
};
use crate::copy;
use crate::element_ids::{
    COMPOSER_AMEND_ID, COMPOSER_AUTHOR_TOGGLE_ID, COMPOSER_COMMIT_ID, COMPOSER_GUIDANCE_SELECTOR,
    COMPOSER_RETARGET_ID, COMPOSER_SELECTOR, COMPOSER_STAGED_SELECTOR,
};
use crate::model::AmendState;
use crate::molecules::panel_header;

pub struct CommitComposer {
    pub amend: bool,
    pub amend_state: AmendState,
    pub staged: usize,
    pub committing: bool,
    pub author_editing: bool,
    pub identity: Option<SharedString>,
}

pub struct AuthorFields {
    pub name: Stateful<Div>,
    pub email: Stateful<Div>,
}

pub struct ComposerHandlers {
    pub on_author: ClickHandler,
    pub on_amend: ClickHandler,
    pub on_retarget: ClickHandler,
    pub on_commit: ClickHandler,
}

fn guidance(props: &CommitComposer) -> Option<SharedString> {
    let line = match props.amend_state {
        AmendState::Off if props.staged == 0 => copy::COMPOSER_NOTHING_STAGED,
        AmendState::Off => return None,
        AmendState::Current => copy::COMPOSER_AMEND_WARNING,
        AmendState::Unknown => copy::COMPOSER_AMEND_GUIDANCE_UNKNOWN,
        AmendState::Moved => copy::COMPOSER_AMEND_GUIDANCE_MOVED,
    };
    Some(SharedString::from(line))
}

pub fn commit_composer(
    summary: Stateful<Div>,
    description: Stateful<Div>,
    author: AuthorFields,
    props: &CommitComposer,
    handlers: ComposerHandlers,
) -> Div {
    let ComposerHandlers { on_author, on_amend, on_retarget, on_commit } = handlers;
    let author_label =
        if props.author_editing { copy::COMPOSER_AUTHOR_RESET } else { copy::COMPOSER_AUTHOR_EDIT };
    let commit_label =
        if props.committing { copy::COMPOSER_COMMITTING } else { copy::COMPOSER_COMMIT };
    surface(SurfaceVariant::Standard)
        .debug_selector(|| COMPOSER_SELECTOR.to_owned())
        .flex_none()
        .child(panel_header(copy::COMPOSER_TITLE))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .min_w_0()
                .px_3()
                .pb_3()
                .child(summary)
                .child(description)
                .children(
                    props
                        .author_editing
                        .then(|| div().flex().gap_2().child(author.name).child(author.email)),
                )
                .child(
                    div().debug_selector(|| COMPOSER_STAGED_SELECTOR.to_owned()).child(muted_text(
                        SharedString::from(copy::staged_count_line(props.staged)),
                    )),
                )
                .children(guidance(props).map(|line| {
                    div()
                        .debug_selector(|| COMPOSER_GUIDANCE_SELECTOR.to_owned())
                        .child(muted_text(line))
                }))
                .children((props.amend_state == AmendState::Moved).then(|| {
                    text_action(
                        COMPOSER_RETARGET_ID,
                        copy::COMPOSER_AMEND_RETARGET,
                        !props.committing,
                        move |event, window, cx| on_retarget(event, window, cx),
                    )
                }))
                .children(props.identity.clone().filter(|_| !props.author_editing).map(muted_text))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(text_action(
                            COMPOSER_AUTHOR_TOGGLE_ID,
                            author_label,
                            !props.committing,
                            move |event, window, cx| on_author(event, window, cx),
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(toggle(
                                    COMPOSER_AMEND_ID,
                                    props.amend,
                                    !props.committing,
                                    move |event, window, cx| on_amend(event, window, cx),
                                ))
                                .child(muted_text(copy::COMPOSER_AMEND)),
                        )
                        .child(
                            action_button(
                                COMPOSER_COMMIT_ID,
                                commit_label,
                                !props.committing,
                                move |event, window, cx| on_commit(event, window, cx),
                            )
                            .flex_none(),
                        ),
                ),
        )
}

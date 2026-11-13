use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::{
    ClickHandler, SurfaceVariant, action_button, muted_text, surface, text_action, toggle,
};
use crate::copy;
use crate::element_ids::{
    COMPOSER_AMEND_ID, COMPOSER_AUTHOR_TOGGLE_ID, COMPOSER_COMMIT_ID, COMPOSER_SELECTOR,
};
use crate::molecules::panel_header;

pub struct CommitComposer {
    pub amend: bool,
    pub committing: bool,
    pub author_editing: bool,
    pub identity: Option<SharedString>,
}

pub struct AuthorFields {
    pub name: Stateful<Div>,
    pub email: Stateful<Div>,
}

pub fn commit_composer(
    summary: Stateful<Div>,
    description: Stateful<Div>,
    author: AuthorFields,
    props: &CommitComposer,
    on_author: ClickHandler,
    on_amend: ClickHandler,
    on_commit: ClickHandler,
) -> Div {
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
                .px_3()
                .pb_3()
                .child(summary)
                .child(description)
                .children(
                    props
                        .author_editing
                        .then(|| div().flex().gap_2().child(author.name).child(author.email)),
                )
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
                        .child(action_button(
                            COMPOSER_COMMIT_ID,
                            commit_label,
                            !props.committing,
                            move |event, window, cx| on_commit(event, window, cx),
                        )),
                ),
        )
}

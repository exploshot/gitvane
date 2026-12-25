use gpui::prelude::*;
use gpui::{Div, div};
use shared_types::DiffSide;
use shared_types::automatic_review::{ReviewFinding, StoredAutomaticReview};

use crate::atoms::{
    ActionHandler, action_press, highlight_card, muted_text, section_title, text_action,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_NOTES_AGAIN_ID, REVIEW_NOTES_SELECTOR, review_note_go_id, review_note_hide_id,
};
use crate::model::{NoteAction, note_groups, note_status};
use crate::molecules::content_layout as layout;

#[derive(Clone, Copy)]
pub struct ReviewNotes<'a> {
    pub review: Option<&'a StoredAutomaticReview>,
    pub shown_head: Option<&'a str>,
    pub on_note: &'a ActionHandler<NoteAction>,
    pub review_again: bool,
}

fn note_row(note: &ReviewFinding, open: bool, on_note: &ActionHandler<NoteAction>) -> Div {
    let path = note.file_path.as_str();
    let go_to = NoteAction::GoTo {
        path: path.to_owned(),
        line: (note.side == DiffSide::New).then_some(note.line),
    };
    let actions = layout::wrap(layout::NORMAL)
        .child(text_action(
            review_note_go_id(&note.id),
            copy::NOTE_GO_TO_LINE,
            action_press(on_note, go_to),
        ))
        .children(open.then(|| {
            text_action(
                review_note_hide_id(&note.id),
                copy::NOTE_NOT_USEFUL,
                action_press(on_note, NoteAction::NotUseful(note.id.clone())),
            )
        }));
    highlight_card()
        .gap_1()
        .child(section_title(note.title.as_str().to_owned()))
        .child(muted_text(copy::note_location(path, note.line)))
        .child(div().child(note.failure_case.as_str().to_owned()))
        .child(actions)
}

pub fn review_notes_block(notes: ReviewNotes) -> Div {
    let groups = notes.review.map(|review| note_groups(&review.findings));
    let (open, solved) = match groups {
        Some(groups) => (groups.open, groups.solved),
        None => (Vec::new(), Vec::new()),
    };
    layout::column(layout::NORMAL)
        .debug_selector(|| REVIEW_NOTES_SELECTOR.to_owned())
        .child(section_title(copy::NOTES_TITLE))
        .child(muted_text(copy::NOTES_PRIVATE))
        .children(note_status(notes.review, notes.shown_head).into_iter().map(muted_text))
        .children(notes.review_again.then(|| {
            div().child(text_action(
                REVIEW_NOTES_AGAIN_ID,
                copy::NOTES_REVIEW_AGAIN,
                action_press(notes.on_note, NoteAction::ReviewAgain),
            ))
        }))
        .children(open.into_iter().map(|note| note_row(note, true, notes.on_note)))
        .children((!solved.is_empty()).then(|| muted_text(copy::NOTES_SOLVED)))
        .children(solved.into_iter().map(|note| note_row(note, false, notes.on_note)))
}

use super::{render_table, sanitize};
use crate::copy;
use shared_types::{UndoStep, UndoStepStatus, UndoStepsListing};
use texts::outcomes::undo_effect;

pub fn render(listing: &UndoStepsListing) -> String {
    let mut text = if listing.entries.is_empty() {
        format!("{}\n{}\n", copy::UNDO_TITLE, copy::UNDO_NONE)
    } else {
        let rows = listing.entries.iter().map(row).collect();
        let headers = [
            copy::COMMON_ID_2.as_str(),
            copy::COMMON_KIND_HEADER.as_str(),
            copy::COMMON_STATUS_HEADER.as_str(),
            copy::UNDO_HEADER_CREATED.as_str(),
            copy::UNDO_HEADER_LABEL.as_str(),
            copy::UNDO_HEADER_EFFECT.as_str(),
        ];
        render_table(&copy::UNDO_TITLE, headers, rows)
    };
    if let Some(reason) = listing.stop {
        text.push_str(&format!("{}\n", texts::errors::shown_reason(reason)));
    }
    if !listing.unreadable_entries.is_empty() {
        let line = copy::undo_unreadable(listing.unreadable_entries.len());
        text.push_str(&format!("{line}\n"));
    }
    text
}

fn row(step: &UndoStep) -> [String; 6] {
    [
        sanitize(&step.entry_id),
        texts::words(&step.kind),
        texts::words(&step.status),
        step.created_at_ms.to_string(),
        sanitize(&step.label),
        effect(step),
    ]
}

fn effect(step: &UndoStep) -> String {
    let redo = step.status == UndoStepStatus::Undone;
    let effect = step.ref_effect.as_ref().and_then(|effect| undo_effect(effect, redo));
    effect.map(|effect| sanitize(&effect)).into_iter().collect()
}

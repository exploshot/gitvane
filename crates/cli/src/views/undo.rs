use super::{render_table, sanitize};
use shared_types::{UndoStep, UndoStepStatus, UndoStepsListing};

const TITLE: &str = "Undo journal";
const HEADERS: [&str; 6] = ["ID", "KIND", "STATUS", "CREATED_AT_MS", "LABEL", "NEXT EFFECT"];
const EMPTY: &str = "Undo journal\nNo undo steps.\n";

pub fn render(listing: &UndoStepsListing) -> String {
    let mut text = if listing.entries.is_empty() {
        EMPTY.to_owned()
    } else {
        let rows = listing.entries.iter().map(row).collect();
        render_table(TITLE, HEADERS, rows)
    };
    if !listing.unreadable_entries.is_empty() {
        text.push_str(&format!(
            "{} entry(ies) could not be read\n",
            listing.unreadable_entries.len()
        ));
    }
    text
}

fn row(step: &UndoStep) -> [String; 6] {
    [
        sanitize(&step.entry_id),
        format!("{:?}", step.kind),
        format!("{:?}", step.status),
        step.created_at_ms.to_string(),
        sanitize(&step.label),
        effect(step),
    ]
}

fn effect(step: &UndoStep) -> String {
    let redo = step.status == UndoStepStatus::Undone;
    let effect = step.ref_effect.as_ref().and_then(|effect| effect.describe(redo));
    effect.map(|effect| sanitize(&effect)).into_iter().collect()
}

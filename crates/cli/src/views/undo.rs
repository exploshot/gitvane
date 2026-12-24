use super::{render_table, sanitize};
use shared_types::{UndoStep, UndoStepsListing};

const TITLE: &str = "Undo journal";
const HEADERS: [&str; 5] = ["ID", "KIND", "STATUS", "CREATED_AT_MS", "LABEL"];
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

fn row(step: &UndoStep) -> [String; 5] {
    [
        sanitize(&step.entry_id),
        format!("{:?}", step.kind),
        format!("{:?}", step.status),
        step.created_at_ms.to_string(),
        sanitize(&step.label),
    ]
}

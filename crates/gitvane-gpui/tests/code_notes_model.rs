use std::path::Path;

use gitvane_gpui::model::{CodeNoteChange, CodeNotesModel, NoteTarget};
use shared_types::{DiffSide, ReviewAnchor};
use team_docs::{AuthoredCodeNote, CodeNote, ThreadAnchor};
use workspace_runtime::code_notes::{CodeNoteEntry, CodeNoteOverview};

const FILE: &str = "src/a.rs";
const BLOB: &str = "1111111111111111111111111111111111111111";
const OTHER_BLOB: &str = "2222222222222222222222222222222222222222";

fn entry(id: &str, older_version: bool) -> CodeNoteEntry {
    let anchor = ReviewAnchor {
        file_path: FILE.to_owned(),
        side: DiffSide::New,
        line_start: 3,
        line_end: 4,
        base_oid: OTHER_BLOB.to_owned(),
        head_oid: BLOB.to_owned(),
        context_hash: String::new(),
        target_hash: String::new(),
    };
    let note = CodeNote {
        id: id.to_owned(),
        anchor: ThreadAnchor::kept(anchor),
        text: "text".to_owned(),
        agent: None,
        created_at: 1,
        edited_at: 1,
        removed: false,
    };
    let held = AuthoredCodeNote { device_id: "device".to_owned(), note };
    CodeNoteEntry { held, older_version, unknown_device: false }
}

fn overview(entries: Vec<CodeNoteEntry>) -> CodeNoteOverview {
    CodeNoteOverview { entries, own_device: None, shared: false }
}

#[test]
fn marks_only_the_noted_version_and_ignores_stale_answers() {
    let mut model = CodeNotesModel::default();
    let stale = model.begin(Path::new("/repository"));
    let current = model.begin(Path::new("/repository"));
    assert!(model.apply(current, Ok(overview(vec![entry("a", false)]))).is_none());
    assert!(model.apply(stale, Ok(overview(Vec::new()))).is_none());
    assert_eq!(model.count(FILE), Some(1));
    assert!(model.marked(FILE, 4, Some(BLOB)));
    assert!(model.marked(FILE, 3, None));
    assert!(!model.marked(FILE, 5, Some(BLOB)));
    assert!(!model.marked(FILE, 3, Some(OTHER_BLOB)));

    model.open(FILE.to_owned(), Some(NoteTarget::New(Some(3))));
    assert!(model.take_change().is_none());
    model.type_text("note".to_owned());
    assert!(
        matches!(model.take_change(), Some(CodeNoteChange::Add(draft)) if draft.lines == Some((3, 3)))
    );
    assert!(model.take_change().is_none());
}

use gitvane_gpui::model::{DiffModel, DiffRead, FileLocation, diff_read};
use shared_types::{AppSettings, DiffFile, DiffFileStatus, DiffHunk, DiffScope};

const FILE: &str = "a.rs";
const FILES: [(&str, usize); 2] = [(FILE, 1), ("b.rs", 3)];

fn file(path: &str, hunks: usize) -> DiffFile {
    let hunk = DiffHunk {
        selection: None,
        header: "@@ -1 +1 @@".to_owned(),
        old_start: 1,
        old_lines: 1,
        new_start: 1,
        new_lines: 1,
        lines: Vec::new(),
    };
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some(path.to_owned()),
        new_path: Some(path.to_owned()),
        status: DiffFileStatus::Modified,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks: vec![hunk; hunks],
        content_unchanged: false,
    }
}

#[test]
fn default_settings_show_one_file_at_a_time_in_every_diff_view() {
    let scope = AppSettings::default().diff_scope;
    assert_eq!(scope, DiffScope::PerFile);
    assert_eq!(diff_read(scope, Some(FILE.to_owned())), DiffRead::File(Some(FILE.to_owned())));
}

#[test]
fn a_diff_of_many_files_shows_and_counts_only_the_revealed_file() {
    let mut model = DiffModel::default();
    let generation = model.begin("compare");
    model.apply(generation, Ok(FILES.map(|(path, hunks)| file(path, hunks)).to_vec()));
    for (path, hunks) in FILES {
        assert_eq!(model.reveal_file(path), FileLocation::Row(0));
        assert_eq!(model.hunk_position(0), Some((1, hunks)));
        assert_eq!(model.file_paths_at(model.len()).map(|shown| shown.name), Some(path));
    }
    model.set_scope(DiffScope::Scrolling);
    assert_eq!(model.hunk_position(0), Some((1, FILES.iter().map(|(_, hunks)| hunks).sum())));
}

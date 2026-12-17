use gitvane_gpui::model::{DiffRead, diff_read};
use shared_types::{AppSettings, DiffScope};

const FILE: &str = "a.rs";

#[test]
fn default_settings_show_one_file_at_a_time_in_every_diff_view() {
    let scope = AppSettings::default().diff_scope;
    assert_eq!(scope, DiffScope::PerFile);
    assert_eq!(diff_read(scope, Some(FILE.to_owned())), DiffRead::File(FILE.to_owned()));
}

#[test]
fn scrolling_scope_reads_every_file() {
    assert_eq!(diff_read(DiffScope::Scrolling, Some(FILE.to_owned())), DiffRead::Everything);
}

#[test]
fn per_file_scope_without_selection_prefers_the_first_file() {
    assert_eq!(diff_read(DiffScope::PerFile, None), DiffRead::Preferred(None));
}

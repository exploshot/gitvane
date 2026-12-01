use std::path::PathBuf;

use gitvane_gpui::model::{HostLookupReports, TabEntry, TabKey, TabModel};

#[derive(Debug, Clone, PartialEq)]
struct NamedTab(TabKey);

impl TabEntry for NamedTab {
    fn key(&self) -> TabKey {
        self.0.clone()
    }
}

fn path(name: &str) -> NamedTab {
    NamedTab(TabKey::Repository(PathBuf::from(format!("/work/{name}"))))
}

fn model(names: &[&str]) -> TabModel<NamedTab> {
    let mut model = TabModel::default();
    for name in names {
        model.open(path(name));
    }
    model
}

fn names(model: &TabModel<NamedTab>) -> Vec<String> {
    model
        .tabs()
        .iter()
        .map(|tab| {
            let TabKey::Repository(path) = &tab.0 else { panic!("repository") };
            path.file_name().expect("name").to_string_lossy().into_owned()
        })
        .collect()
}

#[test]
fn opening_a_second_repository_appends_and_activates_it() {
    let mut model = model(&["a"]);
    model.open(path("b"));
    assert_eq!(model.len(), 2);
    assert_eq!(names(&model), ["a", "b"]);
    assert_eq!(model.active_index(), Some(1));
    assert_eq!(model.active(), Some(&path("b")));
}

#[test]
fn opening_an_open_path_activates_it_without_a_duplicate() {
    let mut model = model(&["a", "b"]);
    model.open(path("a"));
    assert_eq!(model.len(), 2);
    assert_eq!(model.active_index(), Some(0));
}

#[test]
fn closing_the_active_tab_activates_its_neighbour() {
    let mut model = model(&["a", "b", "c"]);
    model.activate(1);
    assert_eq!(model.close(1), Some(path("b")));
    assert_eq!(names(&model), ["a", "c"]);
    assert_eq!(model.active_index(), Some(1));
    assert_eq!(model.close(1), Some(path("c")));
    assert_eq!(model.active_index(), Some(0));
}

#[test]
fn closing_a_tab_before_the_active_one_keeps_the_same_repository_active() {
    let mut model = model(&["a", "b", "c"]);
    assert_eq!(model.active(), Some(&path("c")));
    model.close(0);
    assert_eq!(model.active(), Some(&path("c")));
    assert_eq!(model.active_index(), Some(1));
}

#[test]
fn closing_the_last_tab_leaves_no_active_tab() {
    let mut model = model(&["a"]);
    assert!(model.close(0).is_some());
    assert!(model.is_empty());
    assert_eq!(model.active_index(), None);
    assert_eq!(model.close(0), None);
}

#[test]
fn moving_a_tab_reorders_and_the_active_tab_follows_it() {
    let mut model = model(&["a", "b", "c"]);
    model.activate(0);
    assert!(model.move_tab(0, 2));
    assert_eq!(names(&model), ["b", "c", "a"]);
    assert_eq!(model.active(), Some(&path("a")));
    assert!(!model.move_tab(2, 2));
    assert!(!model.move_tab(9, 0));
    assert!(!model.move_tab(2, 99));
    assert_eq!(model.index_of_path(std::path::Path::new("/work/c")), Some(1));
}

#[test]
fn moving_another_tab_past_the_active_one_keeps_the_same_repository_active() {
    let mut model = model(&["a", "b", "c"]);
    model.activate(1);
    model.move_tab(0, 2);
    assert_eq!(model.active(), Some(&path("b")));
    model.move_tab(2, 0);
    assert_eq!(model.active(), Some(&path("b")));
}

#[test]
fn deactivating_keeps_every_tab_and_clears_the_active_one() {
    let mut model = model(&["a", "b"]);
    model.deactivate();
    assert_eq!(model.len(), 2);
    assert_eq!(model.active_index(), None);
    assert_eq!(model.active(), None);
}

#[test]
fn moving_the_active_tab_by_one_stops_at_both_ends() {
    let mut model = model(&["a", "b", "c"]);
    model.activate(1);
    assert!(model.move_active(1));
    assert_eq!(names(&model), ["a", "c", "b"]);
    assert!(!model.move_active(1));
    assert!(model.move_active(-1));
    assert!(model.move_active(-1));
    assert!(!model.move_active(-1));
    assert_eq!(names(&model), ["b", "a", "c"]);
}

#[test]
fn a_host_lookup_failure_is_reported_once_per_endpoint_and_detail() {
    let mut reports = HostLookupReports::default();
    assert!(reports.first_report("ssh://host/repo", "no route"));
    assert!(!reports.first_report("ssh://host/repo", "no route"));
    assert!(reports.first_report("ssh://host/repo", "timed out"));
    assert!(reports.first_report("ssh://other/repo", "no route"));
}

use std::path::{Path, PathBuf};

use gitvane_gpui::model::{TabEntry, TabKey, TabModel};

#[derive(Debug, Clone, PartialEq)]
struct NamedTab(PathBuf);

impl TabEntry for NamedTab {
    fn key(&self) -> TabKey {
        TabKey::Repository(self.0.clone())
    }
}

fn path(name: &str) -> NamedTab {
    NamedTab(PathBuf::from(format!("/work/{name}")))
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
        .map(|tab| tab.0.file_name().expect("name").to_string_lossy().into_owned())
        .collect()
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
fn moving_a_tab_reorders_and_the_active_tab_follows_it() {
    let mut model = model(&["a", "b", "c"]);
    model.activate(0);
    assert!(model.move_tab(0, 2));
    assert_eq!(names(&model), ["b", "c", "a"]);
    assert_eq!(model.active(), Some(&path("a")));
    assert!(!model.move_tab(2, 2));
    assert!(!model.move_tab(9, 0));
    assert!(!model.move_tab(2, 99));
    assert_eq!(model.index_of_path(Path::new("/work/c")), Some(1));
}

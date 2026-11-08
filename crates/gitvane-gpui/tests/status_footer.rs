use std::path::Path;

use gitvane_gpui::copy;
use gitvane_gpui::organisms::repository_label;

const OPENED: &str = "/work/gitvane";

#[test]
fn label_is_the_empty_copy_without_a_current_repository() {
    assert_eq!(repository_label(None).as_ref(), copy::NO_REPOSITORY);
}

#[test]
fn label_is_the_current_repository_path_when_one_is_open() {
    let label = repository_label(Some(Path::new(OPENED)));
    assert_eq!(label.as_ref(), OPENED);
    assert_ne!(label.as_ref(), copy::NO_REPOSITORY);
}

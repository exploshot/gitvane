use gitvane_gpui::copy;
use gitvane_gpui::model::{LabelView, labels_after_add, labels_after_remove};

fn labels(names: &[&str]) -> Vec<LabelView> {
    names.iter().map(|name| LabelView { name: (*name).to_owned(), color: None }).collect()
}

#[test]
fn label_edits_compute_the_full_set() {
    let current = labels(&["bug", "ui"]);
    let current = Some(current.as_slice());
    assert_eq!(
        labels_after_add(current, "  docs ").expect("added"),
        vec!["bug".to_owned(), "ui".to_owned(), "docs".to_owned()]
    );
    assert_eq!(labels_after_add(current, "   "), Err(copy::PR_LABEL_EMPTY));
    assert_eq!(labels_after_add(current, "a,b"), Err(copy::PR_LABEL_SEPARATOR));
    assert_eq!(labels_after_add(current, &"x".repeat(51)), Err(copy::PR_LABEL_TOO_LONG));
    assert_eq!(labels_after_add(current, "BUG"), Err(copy::PR_LABEL_DUPLICATE));
    assert_eq!(labels_after_add(None, "docs"), Err(copy::PR_LABELS_UNKNOWN));
    assert_eq!(labels_after_remove(current, "bug").expect("removed"), vec!["ui".to_owned()]);
    assert_eq!(labels_after_remove(current, "gone"), Err(copy::PR_LABEL_MISSING));
}

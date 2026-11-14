use gitvane_gpui::molecules::issue_ranges;

fn keys(text: &str) -> Vec<&str> {
    issue_ranges(text).into_iter().filter_map(|range| text.get(range)).collect()
}

#[test]
fn finds_keys_at_word_boundaries() {
    assert_eq!(keys("fix(NGG-12): close ABC_9-3, see x/NGG-7"), vec!["NGG-12", "ABC_9-3", "NGG-7"]);
}

#[test]
fn rejects_lowercase_and_malformed_keys() {
    let text = "ngg-12 NGG- -12 1ST-4 NGG-1234567890 NGG-12-x";
    assert!(keys(text).is_empty(), "{:?}", keys(text));
}

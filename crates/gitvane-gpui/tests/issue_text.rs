use gitvane_gpui::molecules::issue_ranges;

fn prefixes() -> Vec<String> {
    vec!["NGG".to_owned(), "ABC_9".to_owned()]
}

fn keys<'a>(text: &'a str, prefixes: &[String]) -> Vec<&'a str> {
    issue_ranges(text, prefixes).into_iter().filter_map(|range| text.get(range)).collect()
}

#[test]
fn finds_bound_prefix_keys_at_word_boundaries() {
    let text = "fix(NGG-12): close ABC_9-3, see x/NGG-7, NGG-12-fix lk-NGG-12";
    assert_eq!(keys(text, &prefixes()), vec!["NGG-12", "ABC_9-3", "NGG-7", "NGG-12", "NGG-12"]);
}

#[test]
fn rejects_unbound_prefixes_and_malformed_keys() {
    let text = "UTF-8 SHA-256 ISO-8601 X-1 ngg-12 NGG- -12 NGG-1234567890 NGG--1 NGG 12";
    assert!(keys(text, &prefixes()).is_empty(), "{:?}", keys(text, &prefixes()));
    assert!(keys("NGG-12", &[]).is_empty());
}

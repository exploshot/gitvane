use shared_types::{compare_names, compare_tags};

#[test]
fn numbers_inside_names_are_ordered_by_value() {
    let mut names = vec![
        "beta.11",
        "beta.2",
        "build-100000000000000000000000000",
        "beta.10",
        "beta.1",
        "build-99999999999999999999999999",
        "beta.01",
    ];
    names.sort_by(|left, right| compare_names(left, right));
    assert_eq!(
        names,
        [
            "beta.01",
            "beta.1",
            "beta.2",
            "beta.10",
            "beta.11",
            "build-99999999999999999999999999",
            "build-100000000000000000000000000",
        ]
    );
}

#[test]
fn a_final_release_follows_its_pre_releases() {
    let mut tags = vec!["nightly", "v1.0.0", "v1.0.0-beta.10", "v1.0.0-beta.2", "v0.9.0"];
    tags.sort_by(|left, right| compare_tags(left, right));
    assert_eq!(tags, ["v0.9.0", "v1.0.0-beta.2", "v1.0.0-beta.10", "v1.0.0", "nightly"]);
}

use shared_types::forge_repository::ForgeRepositoryQuery;

#[test]
fn github_search_text_cannot_inject_qualifiers() {
    for search in ["user:other", "tool -user:other", "org:other tool"] {
        let query = ForgeRepositoryQuery::new(Some(search.to_owned()), Some("mine".to_owned()), 1);
        assert!(query.is_err());
    }
    assert!(ForgeRepositoryQuery::new(Some("tool".to_owned()), Some("mine".to_owned()), 1).is_ok());
}

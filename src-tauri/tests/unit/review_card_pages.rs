use super::*;

const PAGE_LOOKUP_FILE_COUNT: usize = 3;

#[tokio::test]
async fn concurrent_file_diffs_use_pages_without_loading_full_analysis() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis =
        publish_card_fixture_with_stacks(&fixture, PAGE_LOOKUP_FILE_COUNT, "parallel", Some(1))
            .await;
    assert_eq!(analysis.files.len(), PAGE_LOOKUP_FILE_COUNT);
    assert_eq!(analysis.stacks.len(), 1);
    let before = fixture.store.review_analysis_load_count();
    let page_decodes = fixture.store.review_analysis_page_decode_count().unwrap();
    let first = get_review_file_diff_impl(
        analysis.scope.clone(),
        analysis.files[0].id.clone(),
        JobId { query_key: "page-parallel-first".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    );
    let last = get_review_file_diff_impl(
        analysis.scope.clone(),
        analysis.files[PAGE_LOOKUP_FILE_COUNT - 1].id.clone(),
        JobId { query_key: "page-parallel-last".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    );
    let (first, last) = tokio::join!(first, last);
    assert!(first.unwrap().is_some());
    assert!(last.unwrap().is_some());
    assert_eq!(fixture.store.review_analysis_load_count(), before);
    assert_eq!(fixture.store.review_analysis_page_decode_count().unwrap() - page_decodes, 1);
}

#[tokio::test]
async fn repeated_cards_from_one_stack_decode_one_page() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis =
        publish_card_fixture_with_stacks(&fixture, PAGE_LOOKUP_FILE_COUNT, "repeated", Some(1))
            .await;
    assert_eq!(analysis.stacks.len(), 1);
    let page_decodes = fixture.store.review_analysis_page_decode_count().unwrap();
    for (index, file) in analysis.files.iter().enumerate() {
        let diff = get_review_file_diff_impl(
            analysis.scope.clone(),
            file.id.clone(),
            JobId { query_key: format!("repeated-card-{index}"), sequence: 1 },
            &fixture.store,
            &fixture.provider,
            &fixture.service,
        )
        .await
        .unwrap();
        assert!(diff.is_some());
    }
    assert_eq!(fixture.store.review_analysis_page_decode_count().unwrap() - page_decodes, 1);
}

#[tokio::test]
async fn missing_file_id_never_loads_full_analysis() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = publish_card_fixture(&fixture, PAGE_LOOKUP_FILE_COUNT, "missing").await;
    let before = fixture.store.review_analysis_load_count();
    let diff = get_review_file_diff_impl(
        analysis.scope,
        "file-not-in-manifest".to_owned(),
        JobId { query_key: "page-missing".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    )
    .await
    .unwrap();
    assert!(diff.is_none());
    assert_eq!(fixture.store.review_analysis_load_count(), before);
}

#[tokio::test]
async fn superseded_file_page_does_not_return_a_diff() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let old = publish_card_fixture(&fixture, PAGE_LOOKUP_FILE_COUNT, "old-page").await;
    let current = publish_card_fixture(&fixture, PAGE_LOOKUP_FILE_COUNT, "current-page").await;
    assert_ne!(old.scope.head_oid, current.scope.head_oid);
    let before = fixture.store.review_analysis_load_count();
    let diff = get_review_file_diff_impl(
        old.scope,
        old.files[0].id.clone(),
        JobId { query_key: "page-superseded".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    )
    .await
    .unwrap();
    assert!(diff.is_none());
    assert_eq!(fixture.store.review_analysis_load_count(), before);
}

#[tokio::test]
async fn store_file_lookup_returns_only_the_requested_file() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = publish_card_fixture(&fixture, PAGE_LOOKUP_FILE_COUNT, "lookup").await;
    assert_eq!(analysis.files.len(), PAGE_LOOKUP_FILE_COUNT);
    let before = fixture.store.review_analysis_load_count();
    let expected = &analysis.files[PAGE_LOOKUP_FILE_COUNT - 1];
    let file = fixture
        .store
        .get_review_analysis_file(analysis.scope, expected.id.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&file, expected);
    assert_eq!(fixture.store.review_analysis_load_count(), before);
}

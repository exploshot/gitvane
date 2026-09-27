use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

const SINGLEFLIGHT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);
const SINGLEFLIGHT_FILE_COUNT: usize = 2;

struct BlockedDecode {
    released: Arc<(Mutex<bool>, std::sync::Condvar)>,
}

impl BlockedDecode {
    fn new() -> Self {
        Self { released: Arc::new((Mutex::new(false), std::sync::Condvar::new())) }
    }

    fn release(&self) {
        let (released, condition) = self.released.as_ref();
        *released.lock().unwrap() = true;
        condition.notify_all();
    }
}

impl Drop for BlockedDecode {
    fn drop(&mut self) {
        self.release();
    }
}

#[tokio::test]
async fn newer_card_completes_while_superseded_cold_analysis_decode_is_blocked() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let old_analysis = publish_card_fixture(&fixture, SINGLEFLIGHT_FILE_COUNT, "old").await;
    let old_head = old_analysis.scope.head_oid.clone();
    let entered = Arc::new(Notify::new());
    let blocked = BlockedDecode::new();
    fixture
        .store
        .set_review_analysis_decode_hook(Arc::new({
            let entered = Arc::clone(&entered);
            let released = Arc::clone(&blocked.released);
            move |scope| {
                if scope.head_oid == old_head {
                    entered.notify_one();
                    let (released, condition) = released.as_ref();
                    let mut released = released.lock().unwrap();
                    while !*released {
                        released = condition.wait(released).unwrap();
                    }
                }
                Ok(())
            }
        }))
        .unwrap();
    let old = get_review_file_diff_impl(
        old_analysis.scope.clone(),
        old_analysis.files[0].id.clone(),
        JobId { query_key: "cold-singleflight-card".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    );
    tokio::pin!(old);
    tokio::select! {
        _ = &mut old => panic!("cold read completed before its decode was released"),
        signal = tokio::time::timeout(SINGLEFLIGHT_DEADLINE, entered.notified()) => signal.unwrap(),
    }
    let newest = publish_card_fixture(&fixture, SINGLEFLIGHT_FILE_COUNT, "newest").await;
    assert_eq!(newest.files.len(), SINGLEFLIGHT_FILE_COUNT);
    let new_read = get_review_file_diff_impl(
        newest.scope.clone(),
        newest.files[0].id.clone(),
        JobId { query_key: "cold-singleflight-card".to_owned(), sequence: 2 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    );
    assert!(tokio::time::timeout(SINGLEFLIGHT_DEADLINE, new_read)
        .await
        .unwrap()
        .unwrap()
        .is_some());
    assert!(!*blocked.released.0.lock().unwrap());
    assert!(tokio::time::timeout(SINGLEFLIGHT_DEADLINE, old).await.unwrap().is_err());
    blocked.release();
}

#[tokio::test]
async fn concurrent_cards_share_one_cold_analysis_load() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = publish_card_fixture(&fixture, SINGLEFLIGHT_FILE_COUNT, "shared").await;
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let service = ReviewRepositoryService::new(fixture.directory.path().join("app"))
        .with_card_analysis_load_hook(Arc::new({
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            let calls = Arc::clone(&calls);
            move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                let entered = Arc::clone(&entered);
                let release = Arc::clone(&release);
                Box::pin(async move {
                    entered.notify_one();
                    release.notified().await;
                    Ok(())
                })
            }
        }));
    let before = fixture.store.review_analysis_load_count();
    let first = service.card_analysis(&fixture.store, &analysis.scope);
    tokio::pin!(first);
    tokio::select! {
        _ = &mut first => panic!("cold read completed before release"),
        signal = tokio::time::timeout(SINGLEFLIGHT_DEADLINE, entered.notified()) => signal.unwrap(),
    }
    let second = service.card_analysis(&fixture.store, &analysis.scope);
    tokio::pin!(second);
    std::future::poll_fn(|context| {
        assert!(std::future::Future::poll(second.as_mut(), context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    fixture
        .store
        .snapshot_review_publication(crate::review_repository::card_selector(&analysis.scope))
        .await
        .unwrap();
    std::future::poll_fn(|context| {
        assert!(std::future::Future::poll(second.as_mut(), context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    release.notify_one();
    let (first, second) =
        tokio::time::timeout(SINGLEFLIGHT_DEADLINE, async { tokio::join!(first, second) })
            .await
            .unwrap();
    let first = first.unwrap().unwrap();
    let second = second.unwrap().unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.store.review_analysis_load_count() - before, 1);
}

#[tokio::test]
async fn failed_cold_analysis_load_does_not_retain_a_cache_slot() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = publish_card_fixture(&fixture, SINGLEFLIGHT_FILE_COUNT, "failed").await;
    let calls = Arc::new(AtomicUsize::new(0));
    let service = ReviewRepositoryService::new(fixture.directory.path().join("app"))
        .with_card_analysis_load_hook(Arc::new({
            let calls = Arc::clone(&calls);
            move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async {
                    Err(repository_refused(ReviewRepositoryRejection::StorageUnavailable))
                })
            }
        }));
    for expected_calls in 1..=SINGLEFLIGHT_FILE_COUNT {
        assert!(service.card_analysis(&fixture.store, &analysis.scope).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), expected_calls);
        assert_eq!(service.card_analysis_cache_size().unwrap(), 0);
    }
}

#[tokio::test]
async fn superseded_card_keeps_same_key_cold_analysis_load_alive() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = publish_card_fixture(&fixture, SINGLEFLIGHT_FILE_COUNT, "same-key").await;
    assert_eq!(analysis.files.len(), SINGLEFLIGHT_FILE_COUNT);
    let entered = Arc::new(Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let blocked = BlockedDecode::new();
    fixture
        .store
        .set_review_analysis_decode_hook(Arc::new({
            let entered = Arc::clone(&entered);
            let calls = Arc::clone(&calls);
            let released = Arc::clone(&blocked.released);
            move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                entered.notify_one();
                let (released, condition) = released.as_ref();
                let mut released = released.lock().unwrap();
                while !*released {
                    released = condition.wait(released).unwrap();
                }
                Ok(())
            }
        }))
        .unwrap();
    let before = fixture.store.review_analysis_load_count();
    let old = get_review_file_diff_impl(
        analysis.scope.clone(),
        analysis.files[0].id.clone(),
        JobId { query_key: "same-key-singleflight-card".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    );
    tokio::pin!(old);
    tokio::select! {
        _ = &mut old => panic!("cold read completed before its decode was released"),
        signal = tokio::time::timeout(SINGLEFLIGHT_DEADLINE, entered.notified()) => signal.unwrap(),
    }
    let newest = get_review_file_diff_impl(
        analysis.scope.clone(),
        analysis.files[1].id.clone(),
        JobId { query_key: "same-key-singleflight-card".to_owned(), sequence: 2 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    );
    tokio::pin!(newest);
    std::future::poll_fn(|context| {
        assert!(std::future::Future::poll(newest.as_mut(), context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    assert!(tokio::time::timeout(SINGLEFLIGHT_DEADLINE, old).await.unwrap().is_err());
    assert_eq!(fixture.service.card_analysis_cache_size().unwrap(), 1);
    blocked.release();
    assert!(tokio::time::timeout(SINGLEFLIGHT_DEADLINE, newest).await.unwrap().unwrap().is_some());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.store.review_analysis_load_count() - before, 1);
}

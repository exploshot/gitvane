use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use providers::release::{
    RegistryReleaseTransport, ReleaseBody, ReleaseHttp, ReleaseHttpFuture, ReleaseHttpRequest,
    ReleaseResponse, lookup_release,
};
use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::dependency_insights::{DependencyIdentity, DependencyInsightSettings, Ecosystem};

const FIXTURES: &str = include_str!("fixtures/release/identities.json");
const MIN_FIXTURE_POPULATION: usize = 8;
const NEXT_REQUEST_OBSERVATION: Duration = Duration::from_millis(1_500);
const FIRST_REQUEST_COUNT: usize = 1;
const BOTH_REGISTRY_REQUEST_COUNT: usize = 2;
const TEST_CONSTRAINT: &str = "*";
const TEST_INSTALLED: Option<&str> = Some("1.0.0");

struct EmptyBody;

impl ReleaseBody for EmptyBody {
    fn next_chunk(&mut self) -> ReleaseHttpFuture<'_, Option<Vec<u8>>> {
        Box::pin(async { Ok(None) })
    }
}

struct RateLimitedHttp {
    requests: Arc<AtomicUsize>,
    crates_schedule: tokio::sync::Mutex<Option<tokio::time::Instant>>,
    npm_schedule: tokio::sync::Mutex<Option<tokio::time::Instant>>,
}

impl ReleaseHttp for RateLimitedHttp {
    fn request_schedule(
        &self,
        ecosystem: Ecosystem,
    ) -> &tokio::sync::Mutex<Option<tokio::time::Instant>> {
        match ecosystem {
            Ecosystem::CratesIo => &self.crates_schedule,
            Ecosystem::Npm => &self.npm_schedule,
        }
    }

    fn get(&self, _request: ReleaseHttpRequest) -> ReleaseHttpFuture<'_, ReleaseResponse> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(ReleaseResponse {
                status: StatusCode::TOO_MANY_REQUESTS,
                headers: HeaderMap::new(),
                content_length: None,
                body: Box::new(EmptyBody),
            })
        })
    }
}

#[tokio::test]
async fn registry_429_without_retry_after_delays_the_next_request() {
    let identities: Vec<DependencyIdentity> = serde_json::from_str(FIXTURES).expect("identities");
    assert!(identities.len() >= MIN_FIXTURE_POPULATION);
    let identity = identities
        .into_iter()
        .find(|identity| identity.source.is_public_registry())
        .expect("public identity");
    let settings = DependencyInsightSettings {
        network_mode: shared_types::DependencyNetworkMode::Online,
        ..DependencyInsightSettings::default()
    };
    let requests = Arc::new(AtomicUsize::new(0));
    let transport = RegistryReleaseTransport::new(RateLimitedHttp {
        requests: requests.clone(),
        crates_schedule: tokio::sync::Mutex::new(None),
        npm_schedule: tokio::sync::Mutex::new(None),
    });
    let first =
        lookup_release(&settings, &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport).await;
    assert!(matches!(
        first,
        Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleaseRateLimited {
                retry_after_seconds: None,
                ..
            }
        })
    ));
    assert_eq!(requests.load(Ordering::SeqCst), FIRST_REQUEST_COUNT);
    let second = tokio::time::timeout(
        NEXT_REQUEST_OBSERVATION,
        lookup_release(&settings, &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport),
    )
    .await;
    assert!(second.is_err(), "a second registry request escaped the fallback cooldown");
    assert_eq!(requests.load(Ordering::SeqCst), FIRST_REQUEST_COUNT);
}

#[tokio::test]
async fn crates_rate_limit_does_not_delay_npm_request() {
    let identities: Vec<DependencyIdentity> = serde_json::from_str(FIXTURES).expect("identities");
    assert!(identities.len() >= MIN_FIXTURE_POPULATION);
    let public: Vec<_> =
        identities.into_iter().filter(|identity| identity.source.is_public_registry()).collect();
    assert!(public.len() >= BOTH_REGISTRY_REQUEST_COUNT);
    let crates = public
        .iter()
        .find(|identity| identity.ecosystem == Ecosystem::CratesIo)
        .expect("public crate");
    let npm = public
        .iter()
        .find(|identity| identity.ecosystem == Ecosystem::Npm)
        .expect("public npm package");
    let settings = DependencyInsightSettings {
        network_mode: shared_types::DependencyNetworkMode::Online,
        ..DependencyInsightSettings::default()
    };
    let requests = Arc::new(AtomicUsize::new(0));
    let transport = RegistryReleaseTransport::new(RateLimitedHttp {
        requests: requests.clone(),
        crates_schedule: tokio::sync::Mutex::new(None),
        npm_schedule: tokio::sync::Mutex::new(None),
    });
    let first =
        lookup_release(&settings, crates, TEST_CONSTRAINT, TEST_INSTALLED, &transport).await;
    assert!(matches!(
        first,
        Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleaseRateLimited { .. }
        })
    ));
    let second = tokio::time::timeout(
        NEXT_REQUEST_OBSERVATION,
        lookup_release(&settings, npm, TEST_CONSTRAINT, TEST_INSTALLED, &transport),
    )
    .await
    .expect("npm request waited for crates.io cooldown");
    assert!(matches!(
        second,
        Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleaseRateLimited { .. }
        })
    ));
    assert_eq!(requests.load(Ordering::SeqCst), BOTH_REGISTRY_REQUEST_COUNT);
}

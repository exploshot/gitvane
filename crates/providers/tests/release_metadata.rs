use std::sync::Mutex;

use providers::release::{
    ReleaseFuture, ReleaseRequest, ReleaseTransport, lookup_release, lookup_release_dated,
};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::dependency_insights::{
    DependencyIdentity, DependencyInsightSettings, Ecosystem, MAX_DEPENDENCY_NAME_BYTES,
    ReleaseAvailability,
};

const TEST_CONSTRAINT: &str = "*";
const TEST_INSTALLED: Option<&str> = Some("1.0.0");
const MIN_FIXTURE_POPULATION: usize = 8;
const MIN_PRIVATE_POPULATION: usize = 6;
const MIN_PUBLIC_POPULATION: usize = 2;
const NO_REQUESTS: usize = 0;
const NAME_OVERFLOW_BYTES: usize = 1;
const NAME_CHARACTER: &str = "a";
const FIXTURES: &str = include_str!("fixtures/release/identities.json");

#[derive(Default)]
struct FakeTransport {
    requests: Mutex<Vec<(Ecosystem, String)>>,
}

impl ReleaseTransport for FakeTransport {
    fn lookup(&self, request: ReleaseRequest) -> ReleaseFuture<'_> {
        Box::pin(async move {
            self.requests
                .lock()
                .expect("request log")
                .push((request.ecosystem(), request.package().as_str().to_owned()));
            Ok(ReleaseAvailability::default())
        })
    }
}

fn identities() -> Vec<DependencyIdentity> {
    let values: Vec<DependencyIdentity> = serde_json::from_str(FIXTURES).expect("identities");
    assert!(values.len() >= MIN_FIXTURE_POPULATION);
    values
}

fn online_settings() -> DependencyInsightSettings {
    DependencyInsightSettings {
        offline_only: false,
        online_scan_enabled: true,
        ..DependencyInsightSettings::default()
    }
}

#[tokio::test]
async fn online_scan_disabled_never_issues_a_request() {
    let transport = FakeTransport::default();
    let settings = DependencyInsightSettings::default();
    for identity in identities() {
        for settings in [
            settings.clone(),
            DependencyInsightSettings { offline_only: false, ..settings.clone() },
            DependencyInsightSettings { online_scan_enabled: true, ..settings.clone() },
        ] {
            let error =
                lookup_release(&settings, &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
                    .await
                    .expect_err("disabled scan must refuse");
            assert!(matches!(
                error,
                Error::DependencyInsights {
                    reason: DependencyInsightsRejection::OnlineScanDisabled
                }
            ));
        }
    }
    assert_eq!(transport.requests.lock().expect("request log").len(), NO_REQUESTS);
}

#[tokio::test]
async fn private_and_git_source_packages_are_never_transmitted() {
    let transport = FakeTransport::default();
    let settings = online_settings();
    let (public, private): (Vec<_>, Vec<_>) =
        identities().into_iter().partition(|identity| identity.source.is_public_registry());
    assert!(private.len() >= MIN_PRIVATE_POPULATION);
    assert!(public.len() >= MIN_PUBLIC_POPULATION);
    for identity in &private {
        let error =
            lookup_release(&settings, identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
                .await
                .expect_err("nonpublic source must refuse");
        assert!(matches!(
            error,
            Error::DependencyInsights {
                reason: DependencyInsightsRejection::PrivateSourceNotTransmittable { .. }
            }
        ));
    }
    assert_eq!(transport.requests.lock().expect("request log").len(), NO_REQUESTS);
    for identity in &public {
        lookup_release(&settings, identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
            .await
            .expect("public request");
    }
    let requests = transport.requests.lock().expect("request log");
    assert_eq!(requests.len(), public.len());
    for ((ecosystem, name), identity) in requests.iter().zip(&public) {
        assert_eq!(*ecosystem, identity.ecosystem);
        assert_eq!(*name, identity.name);
    }
}

#[tokio::test]
async fn oversized_public_name_never_reaches_transport() {
    let transport = FakeTransport::default();
    let mut identity = identities()
        .into_iter()
        .find(|identity| identity.source.is_public_registry())
        .expect("public fixture");
    identity.name = NAME_CHARACTER.repeat(MAX_DEPENDENCY_NAME_BYTES + NAME_OVERFLOW_BYTES);
    let error =
        lookup_release(&online_settings(), &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
            .await
            .expect_err("oversized name must refuse");
    assert!(matches!(
        error,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::DependencyNameTooLong { .. }
        }
    ));
    assert_eq!(transport.requests.lock().expect("request log").len(), NO_REQUESTS);
}

use providers::release::{
    MAX_RELEASE_RESPONSE_BYTES, RELEASE_USER_AGENT, RegistryReleaseTransport, ReleaseBody,
    ReleaseHttp, ReleaseHttpFuture, ReleaseHttpRequest, ReleaseResponse,
    release_retry_delay_seconds,
};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT};
use reqwest::{StatusCode, Url};
use shared_types::dependency_insights::ReleaseState;
use std::collections::VecDeque;
use std::sync::Arc;

const FALLBACK_RETRY_SECONDS: u64 = 60;
const MIN_RETRY_SECONDS: u64 = 1;
const MAX_RETRY_SECONDS: u64 = 86_400;
const MAX_COOLDOWN_LOOKUP_WAIT_MILLIS: u64 = 100;
const MIN_MALFORMED_CONSTRAINT_CASES: usize = 5;

#[test]
fn missing_or_malformed_registry_retry_after_uses_fallback_cooldown() {
    let missing = HeaderMap::new();
    assert_eq!(release_retry_delay_seconds(&missing), (None, FALLBACK_RETRY_SECONDS));
    let mut malformed = HeaderMap::new();
    malformed.insert(RETRY_AFTER, HeaderValue::from_static("not a date or seconds"));
    assert_eq!(release_retry_delay_seconds(&malformed), (None, FALLBACK_RETRY_SECONDS));
    let mut immediate = HeaderMap::new();
    immediate.insert(RETRY_AFTER, HeaderValue::from_static("0"));
    assert_eq!(release_retry_delay_seconds(&immediate), (Some(0), MIN_RETRY_SECONDS));
    let mut excessive = HeaderMap::new();
    excessive.insert(RETRY_AFTER, HeaderValue::from_static("999999"));
    assert_eq!(release_retry_delay_seconds(&excessive), (Some(999_999), MAX_RETRY_SECONDS));
}

#[test]
fn overflowing_numeric_registry_retry_after_uses_maximum_cooldown() {
    let mut headers = HeaderMap::new();
    let overflowing_seconds = format!("{}0", u64::MAX);
    headers.insert(RETRY_AFTER, HeaderValue::from_str(&overflowing_seconds).expect("header"));
    assert_eq!(release_retry_delay_seconds(&headers), (Some(MAX_RETRY_SECONDS), MAX_RETRY_SECONDS));
}

#[derive(Clone)]
struct FakeHttp {
    response: Arc<Mutex<Option<ReleaseResponse>>>,
    requests: Arc<Mutex<Vec<(Url, HeaderMap)>>>,
    crates_schedule: Arc<tokio::sync::Mutex<Option<tokio::time::Instant>>>,
    npm_schedule: Arc<tokio::sync::Mutex<Option<tokio::time::Instant>>>,
}

struct FakeBody(VecDeque<Vec<u8>>);

impl ReleaseBody for FakeBody {
    fn next_chunk(&mut self) -> ReleaseHttpFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move { Ok(self.0.pop_front()) })
    }
}

impl FakeHttp {
    fn response(status: StatusCode, bytes: &[u8], headers: HeaderMap, length: Option<u64>) -> Self {
        Self {
            response: Arc::new(Mutex::new(Some(ReleaseResponse {
                status,
                headers,
                content_length: length,
                body: Box::new(FakeBody(VecDeque::from([bytes.to_vec()]))),
            }))),
            requests: Arc::new(Mutex::new(Vec::new())),
            crates_schedule: Arc::new(tokio::sync::Mutex::new(None)),
            npm_schedule: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }
}

impl ReleaseHttp for FakeHttp {
    fn request_schedule(
        &self,
        ecosystem: Ecosystem,
    ) -> &tokio::sync::Mutex<Option<tokio::time::Instant>> {
        match ecosystem {
            Ecosystem::CratesIo => &self.crates_schedule,
            Ecosystem::Npm => &self.npm_schedule,
        }
    }

    fn get(&self, request: ReleaseHttpRequest) -> ReleaseHttpFuture<'_, ReleaseResponse> {
        Box::pin(async move {
            self.requests
                .lock()
                .expect("requests")
                .push((request.url().clone(), request.headers().clone()));
            Ok(self.response.lock().expect("response").take().expect("one response"))
        })
    }
}

#[tokio::test]
async fn token_absent_uses_unauthenticated_path_and_reports_rate_limit() {
    let public: Vec<_> =
        identities().into_iter().filter(|identity| identity.source.is_public_registry()).collect();
    assert!(public.len() >= MIN_PUBLIC_POPULATION);
    for identity in public {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("0"));
        let http = FakeHttp::response(StatusCode::TOO_MANY_REQUESTS, b"", headers, None);
        let transport = RegistryReleaseTransport::new(http.clone());
        let error = lookup_release(
            &online_settings(),
            &identity,
            TEST_CONSTRAINT,
            TEST_INSTALLED,
            &transport,
        )
        .await
        .expect_err("rate limited");
        assert!(matches!(
            error,
            Error::DependencyInsights {
                reason: DependencyInsightsRejection::ReleaseRateLimited {
                    retry_after_seconds: Some(0),
                    ..
                }
            }
        ));
        let requests = http.requests.lock().expect("requests");
        assert!(!requests.is_empty());
        for (url, headers) in requests.iter() {
            assert_eq!(url.scheme(), "https");
            assert!(!headers.contains_key(AUTHORIZATION));
            assert_eq!(headers[USER_AGENT], RELEASE_USER_AGENT);
        }
    }
}

#[tokio::test]
async fn long_registry_cooldown_returns_rate_limit_without_waiting_for_timeout() {
    let identity = identities()
        .into_iter()
        .find(|identity| identity.source.is_public_registry())
        .expect("public fixture");
    let mut headers = HeaderMap::new();
    headers.insert(RETRY_AFTER, HeaderValue::from_static("86400"));
    let http = FakeHttp::response(StatusCode::TOO_MANY_REQUESTS, b"", headers, None);
    let transport = RegistryReleaseTransport::new(http.clone());
    let first =
        lookup_release(&online_settings(), &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
            .await
            .expect_err("initial rate limit");
    assert!(matches!(
        first,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleaseRateLimited {
                retry_after_seconds: Some(MAX_RETRY_SECONDS),
                ..
            }
        }
    ));
    let second = tokio::time::timeout(
        std::time::Duration::from_millis(MAX_COOLDOWN_LOOKUP_WAIT_MILLIS),
        lookup_release(&online_settings(), &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport),
    )
    .await
    .expect("cooldown result must be prompt")
    .expect_err("cooldown remains rate limited");
    assert!(matches!(
        second,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleaseRateLimited { .. }
        }
    ));
    assert_eq!(http.requests.lock().expect("requests").len(), 1);
}

#[tokio::test]
async fn invalid_release_payload_yields_unknown_not_green() {
    let public: Vec<_> =
        identities().into_iter().filter(|identity| identity.source.is_public_registry()).collect();
    assert!(public.len() >= MIN_PUBLIC_POPULATION);
    for identity in public {
        let http = FakeHttp::response(
            StatusCode::OK,
            br#"{"versions": "not releases"}"#,
            HeaderMap::new(),
            None,
        );
        let transport = RegistryReleaseTransport::new(http.clone());
        let mut availability = ReleaseAvailability::default();
        let outcome = lookup_release(
            &online_settings(),
            &identity,
            TEST_CONSTRAINT,
            TEST_INSTALLED,
            &transport,
        )
        .await;
        assert!(outcome.is_err(), "invalid payload must carry a typed rejection");
        match outcome {
            Ok(value) => availability = value,
            Err(error) => assert!(matches!(
                error,
                Error::DependencyInsights {
                    reason: DependencyInsightsRejection::ReleasePayloadInvalid { .. }
                }
            )),
        }
        assert_eq!(http.requests.lock().expect("requests").len(), 1);
        assert_eq!(availability.state, ReleaseState::Unknown);
        assert!(availability.latest_stable_overall.is_none());
    }
}

#[tokio::test]
async fn scoped_npm_names_are_encoded_and_stable_versions_selected() {
    let mut identity = identities()
        .into_iter()
        .find(|identity| {
            identity.ecosystem == Ecosystem::Npm && identity.source.is_public_registry()
        })
        .expect("npm fixture");
    identity.name = "@scope/package".into();
    let bytes = br#"{"name":"@scope/package","versions":{"1.2.0":{"name":"@scope/package","version":"1.2.0"},"2.0.0-beta.1":{"name":"@scope/package","version":"2.0.0-beta.1"},"1.11.0":{"name":"@scope/package","version":"1.11.0"}}}"#;
    let http =
        FakeHttp::response(StatusCode::OK, bytes, HeaderMap::new(), Some(bytes.len() as u64));
    let transport = RegistryReleaseTransport::new(http.clone());
    let value =
        lookup_release(&online_settings(), &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
            .await
            .expect("metadata");
    assert_eq!(value.latest_stable_overall.as_deref(), Some("1.11.0"));
    assert_eq!(value.state, ReleaseState::Known);
    let requests = http.requests.lock().expect("requests");
    assert!(!requests.is_empty());
    assert_eq!(requests[0].0.as_str(), "https://registry.npmjs.org/%40scope%2Fpackage");
}

#[tokio::test]
async fn invalid_package_grammar_never_reaches_http() {
    let public: Vec<_> =
        identities().into_iter().filter(|identity| identity.source.is_public_registry()).collect();
    assert!(public.len() >= MIN_PUBLIC_POPULATION);
    let http = FakeHttp::response(StatusCode::OK, b"{}", HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http.clone());
    let mut refused = 0;
    for mut identity in public {
        for name in ["../escape", "x?query", "x#fragment", "%2fsecret", "@scope/a/b", ""] {
            identity.name = name.into();
            refused += 1;
            assert!(matches!(
                lookup_release(
                    &online_settings(),
                    &identity,
                    TEST_CONSTRAINT,
                    TEST_INSTALLED,
                    &transport
                )
                .await
                .expect_err("invalid grammar"),
                Error::DependencyInsights {
                    reason: DependencyInsightsRejection::ReleasePackageNameInvalid { .. }
                }
            ));
        }
    }
    assert!(refused >= MIN_PUBLIC_POPULATION);
    assert!(http.requests.lock().expect("requests").is_empty());
}

#[tokio::test]
async fn release_http_bounds_and_redirects_are_refused() {
    let identity = identities()
        .into_iter()
        .find(|identity| identity.source.is_public_registry())
        .expect("public fixture");
    let http = FakeHttp::response(
        StatusCode::OK,
        b"",
        HeaderMap::new(),
        Some(MAX_RELEASE_RESPONSE_BYTES + 1),
    );
    let transport = RegistryReleaseTransport::new(http);
    assert!(matches!(
        lookup_release(&online_settings(), &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
            .await
            .expect_err("cap"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleaseResponseOverCap { .. }
        }
    ));
    let http = FakeHttp::response(StatusCode::FOUND, b"", HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http);
    assert!(matches!(
        lookup_release(&online_settings(), &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
            .await
            .expect_err("redirect"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleaseHttpStatusRejected { status: 302, .. }
        }
    ));
}

#[tokio::test]
async fn crates_metadata_excludes_yanked_and_prerelease_versions() {
    let identity = identities()
        .into_iter()
        .find(|identity| {
            identity.ecosystem == Ecosystem::CratesIo && identity.source.is_public_registry()
        })
        .expect("crate fixture");
    let bytes = br#"{"crate":{"name":"public_crate"},"versions":[{"num":"2.0.0","yanked":true},{"num":"3.0.0-beta.1","yanked":false},{"num":"1.2.0","yanked":false}]}"#;
    let http = FakeHttp::response(StatusCode::OK, bytes, HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http.clone());
    let value =
        lookup_release(&online_settings(), &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
            .await
            .expect("metadata");
    assert_eq!(value.latest_stable_overall.as_deref(), Some("1.2.0"));
    let requests = http.requests.lock().expect("requests");
    assert!(!requests.is_empty());
    assert_eq!(requests[0].0.as_str(), "https://crates.io/api/v1/crates/public_crate");
}

#[tokio::test]
async fn release_stream_and_json_limits_are_enforced() {
    let identity = identities()
        .into_iter()
        .find(|identity| {
            identity.ecosystem == Ecosystem::Npm && identity.source.is_public_registry()
        })
        .expect("npm fixture");
    let bytes = vec![b'x'; MAX_RELEASE_RESPONSE_BYTES as usize + 1];
    let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http.clone());
    assert!(matches!(
        lookup_release(&online_settings(), &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
            .await
            .expect_err("stream cap"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleaseResponseOverCap { .. }
        }
    ));
    assert_eq!(http.requests.lock().expect("requests").len(), 1);
    let excessive_depth = providers::release::MAX_RELEASE_JSON_DEPTH + 1;
    let deep = format!("{}0{}", "[".repeat(excessive_depth), "]".repeat(excessive_depth));
    let http = FakeHttp::response(StatusCode::OK, deep.as_bytes(), HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http);
    assert!(matches!(
        lookup_release(&online_settings(), &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
            .await
            .expect_err("depth cap"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleasePayloadInvalid { .. }
        }
    ));
    let duplicate = br#"{"name":"public-package","versions":{"1.0.0":{"name":"public-package","version":"1.0.0"},"1.0.0":{"name":"public-package","version":"1.0.0"}}}"#;
    let http = FakeHttp::response(StatusCode::OK, duplicate, HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http);
    assert!(matches!(
        lookup_release(&online_settings(), &identity, TEST_CONSTRAINT, TEST_INSTALLED, &transport)
            .await
            .expect_err("duplicate versions"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleasePayloadInvalid { .. }
        }
    ));
}

const MIN_RANGE_CASES: usize = 10;
const MIN_RELEASE_CANDIDATES: usize = 8;
const RELEASE_CANDIDATES: &[&str] =
    &["0.2.1", "0.2.9", "0.3.0", "1.0.0", "1.2.0", "1.9.0", "2.0.0", "3.0.0-beta.1"];

fn release_fixture(ecosystem: Ecosystem) -> (DependencyIdentity, Vec<u8>) {
    let identity = identities()
        .into_iter()
        .find(|identity| identity.ecosystem == ecosystem && identity.source.is_public_registry())
        .expect("public ecosystem fixture");
    let payload = match ecosystem {
        Ecosystem::Npm => {
            let versions: serde_json::Map<String, serde_json::Value> = RELEASE_CANDIDATES
                .iter()
                .map(|version| {
                    (
                        version.to_string(),
                        serde_json::json!({"name": identity.name, "version": version}),
                    )
                })
                .collect();
            assert!(versions.len() >= MIN_RELEASE_CANDIDATES);
            serde_json::json!({"name": identity.name, "versions": versions})
        }
        Ecosystem::CratesIo => {
            let versions: Vec<_> = RELEASE_CANDIDATES
                .iter()
                .map(|version| serde_json::json!({"num": version, "yanked": false}))
                .collect();
            assert!(versions.len() >= MIN_RELEASE_CANDIDATES);
            serde_json::json!({"crate": {"name": identity.name}, "versions": versions})
        }
    };
    (identity, serde_json::to_vec(&payload).expect("release JSON"))
}

#[tokio::test]
async fn npm_range_satisfaction_uses_node_semver_semantics() {
    let (identity, bytes) = release_fixture(Ecosystem::Npm);
    let cases = [
        ("1.2.0", Some("1.2.0")),
        ("^1.0.0", Some("1.9.0")),
        ("~1.0.0", Some("1.0.0")),
        ("1.x", Some("1.9.0")),
        ("1", Some("1.9.0")),
        ("*", Some("2.0.0")),
        ("1.0.0 - 1.2.0", Some("1.2.0")),
        ("^0.2.0 || >=2.0.0 <3", Some("2.0.0")),
        ("^0.2.0", Some("0.2.9")),
        (">=1 <2", Some("1.9.0")),
        (">=4", None),
        ("^3.0.0-beta.1", None),
    ];
    let mut observed = 0;
    for (constraint, expected) in cases {
        let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
        let value = lookup_release(
            &online_settings(),
            &identity,
            constraint,
            TEST_INSTALLED,
            &RegistryReleaseTransport::new(http.clone()),
        )
        .await
        .expect("npm range");
        assert_eq!(value.latest_within_constraint.as_deref(), expected, "{constraint}");
        assert_eq!(value.latest_stable_overall.as_deref(), Some("2.0.0"));
        assert_eq!(value.state, ReleaseState::Known);
        assert!(value.major_upgrade);
        observed += http.requests.lock().expect("requests").len();
    }
    assert!(observed >= MIN_RANGE_CASES);
}

#[tokio::test]
async fn cargo_constraints_and_major_upgrade_use_installed_version() {
    let (identity, bytes) = release_fixture(Ecosystem::CratesIo);
    let mut observed = 0;
    for (constraint, installed, within, major) in [
        ("1.0.0", "1.0.0", Some("1.9.0"), true),
        ("=1.0.0", "2.0.0", Some("1.0.0"), false),
        ("~1.0.0", "3.0.0", Some("1.0.0"), false),
        ("^0.2.0", "0.2.1", Some("0.2.9"), true),
    ] {
        let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
        let value = lookup_release(
            &online_settings(),
            &identity,
            constraint,
            Some(installed),
            &RegistryReleaseTransport::new(http.clone()),
        )
        .await
        .expect("cargo constraint");
        assert_eq!(value.latest_within_constraint.as_deref(), within);
        assert_eq!(value.major_upgrade, major);
        observed += http.requests.lock().expect("requests").len();
    }
    assert!(observed >= MIN_PUBLIC_POPULATION);
}

#[tokio::test]
async fn invalid_or_oversized_release_inputs_never_reach_http() {
    let mut refused = 0;
    for ecosystem in [Ecosystem::Npm, Ecosystem::CratesIo] {
        let (identity, bytes) = release_fixture(ecosystem);
        let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
        let transport = RegistryReleaseTransport::new(http.clone());
        let oversized =
            "1".repeat(shared_types::MAX_DEPENDENCY_VERSION_BYTES + NAME_OVERFLOW_BYTES);
        for (constraint, installed) in [
            (oversized.as_str(), TEST_INSTALLED),
            ("*", Some("invalid")),
            ("*", Some(oversized.as_str())),
        ] {
            let error =
                lookup_release(&online_settings(), &identity, constraint, installed, &transport)
                    .await
                    .expect_err("invalid input");
            assert!(matches!(
                error,
                Error::DependencyInsights {
                    reason: DependencyInsightsRejection::ReleasePayloadInvalid { .. }
                }
            ));
            refused += 1;
        }
        assert_eq!(http.requests.lock().expect("requests").len(), NO_REQUESTS);
    }
    assert!(refused >= MIN_PRIVATE_POPULATION);
}

#[tokio::test]
async fn private_git_and_path_names_never_reach_http_with_release_inputs() {
    let private: Vec<_> =
        identities().into_iter().filter(|identity| !identity.source.is_public_registry()).collect();
    assert!(private.len() >= MIN_PRIVATE_POPULATION);
    let http = FakeHttp::response(StatusCode::OK, b"{}", HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http.clone());
    for identity in private {
        for constraint in ["^1", "workspace:*", "git+https://private.example/secret"] {
            let error = lookup_release(
                &online_settings(),
                &identity,
                constraint,
                TEST_INSTALLED,
                &transport,
            )
            .await
            .expect_err("private source refused before parsing");
            assert!(matches!(
                error,
                Error::DependencyInsights {
                    reason: DependencyInsightsRejection::PrivateSourceNotTransmittable { .. }
                }
            ));
        }
    }
    assert_eq!(http.requests.lock().expect("requests").len(), NO_REQUESTS);
}

#[tokio::test]
async fn absent_installed_version_keeps_release_comparison_unknown() {
    let (identity, bytes) = release_fixture(Ecosystem::Npm);
    let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
    let value = lookup_release(
        &online_settings(),
        &identity,
        "*",
        None,
        &RegistryReleaseTransport::new(http.clone()),
    )
    .await
    .expect("unresolved comparison");
    assert_eq!(value, ReleaseAvailability::default());
    assert_eq!(http.requests.lock().expect("requests").len(), NO_REQUESTS);
}

#[tokio::test]
async fn npm_major_upgrade_compares_overall_release_to_installed_major() {
    let (identity, bytes) = release_fixture(Ecosystem::Npm);
    let mut observed = 0;
    for (installed, major) in [("1.9.0", true), ("2.0.0", false), ("3.0.0", false)] {
        let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
        let value = lookup_release(
            &online_settings(),
            &identity,
            "*",
            Some(installed),
            &RegistryReleaseTransport::new(http.clone()),
        )
        .await
        .expect("npm major comparison");
        assert_eq!(value.major_upgrade, major);
        observed += http.requests.lock().expect("requests").len();
    }
    assert!(observed >= MIN_PUBLIC_POPULATION);
}

#[tokio::test]
async fn unsupported_release_constraints_preserve_other_rows_without_network_requests() {
    let mut unsupported = 0;
    let mut known = 0;
    for ecosystem in [Ecosystem::Npm, Ecosystem::CratesIo] {
        let (identity, bytes) = release_fixture(ecosystem);
        let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
        let transport = RegistryReleaseTransport::new(http.clone());
        for constraint in [""] {
            let result = lookup_release(
                &online_settings(),
                &identity,
                constraint,
                TEST_INSTALLED,
                &transport,
            )
            .await
            .expect("unsupported row does not abort scan");
            assert_eq!(result.state, ReleaseState::Unsupported);
            assert!(result.latest_within_constraint.is_none());
            assert!(result.latest_stable_overall.is_none());
            assert!(!result.major_upgrade);
            unsupported += 1;
        }
        assert_eq!(http.requests.lock().expect("requests").len(), NO_REQUESTS);
        let result = lookup_release(
            &online_settings(),
            &identity,
            TEST_CONSTRAINT,
            TEST_INSTALLED,
            &transport,
        )
        .await
        .expect("ordinary row survives");
        assert_eq!(result.state, ReleaseState::Known);
        known += http.requests.lock().expect("requests").len();
    }
    assert!(unsupported >= MIN_PUBLIC_POPULATION);
    assert!(known >= MIN_PUBLIC_POPULATION);
}

#[tokio::test]
async fn malformed_nonempty_release_constraints_are_validation_errors() {
    let mut rejected = 0;
    for ecosystem in [Ecosystem::Npm, Ecosystem::CratesIo] {
        let (identity, bytes) = release_fixture(ecosystem);
        let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
        let transport = RegistryReleaseTransport::new(http.clone());
        for constraint in ["1.2.3.4.5", "not a valid range", ">=>>"] {
            let error = lookup_release(
                &online_settings(),
                &identity,
                constraint,
                TEST_INSTALLED,
                &transport,
            )
            .await
            .expect_err("malformed nonempty constraint must be rejected");
            assert!(matches!(error, Error::Validation { .. }));
            rejected += 1;
        }
        assert_eq!(http.requests.lock().expect("requests").len(), NO_REQUESTS);
    }
    assert!(rejected >= MIN_MALFORMED_CONSTRAINT_CASES);
}

#[tokio::test]
async fn pre_one_breaking_upgrades_are_flagged_for_both_ecosystems() {
    let mut observed = 0;
    for ecosystem in [Ecosystem::Npm, Ecosystem::CratesIo] {
        let (identity, _) = release_fixture(ecosystem);
        for (installed, latest, breaking) in [
            ("0.2.4", "0.9.1", true),
            ("0.2.4", "0.2.9", false),
            ("0.0.4", "0.0.5", true),
            ("0.9.1", "0.2.4", false),
        ] {
            let payload = match ecosystem {
                Ecosystem::Npm => serde_json::json!({"name": identity.name, "versions": {
                    (latest): {"name": identity.name, "version": latest}
                }}),
                Ecosystem::CratesIo => serde_json::json!({"crate": {"name": identity.name},
                    "versions": [{"num": latest, "yanked": false}]}),
            };
            let bytes = serde_json::to_vec(&payload).expect("payload");
            let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
            let result = lookup_release(
                &online_settings(),
                &identity,
                TEST_CONSTRAINT,
                Some(installed),
                &RegistryReleaseTransport::new(http.clone()),
            )
            .await
            .expect("release");
            assert_eq!(result.state, ReleaseState::Known);
            assert_eq!(result.major_upgrade, breaking);
            observed += http.requests.lock().expect("requests").len();
        }
    }
    assert!(observed >= MIN_PRIVATE_POPULATION);
}

#[tokio::test]
async fn release_dates_are_normalised_for_stable_versions_and_bad_timestamps_refused() {
    let identity = identities()
        .into_iter()
        .find(|identity| {
            identity.ecosystem == Ecosystem::Npm && identity.source.is_public_registry()
        })
        .expect("npm fixture");
    let body = |stamp: &str| {
        format!(
            r#"{{"name":"{name}","time":{{"1.0.0":"2024-01-02T03:04:05.678+01:00","2.0.0-beta.1":"{stamp}"}},"versions":{{"1.0.0":{{"name":"{name}","version":"1.0.0"}},"2.0.0-beta.1":{{"name":"{name}","version":"2.0.0-beta.1"}}}}}}"#,
            name = identity.name
        )
    };
    let bytes = body("not a date");
    let http = FakeHttp::response(StatusCode::OK, bytes.as_bytes(), HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http.clone());
    let value = lookup_release_dated(
        &online_settings(),
        &identity,
        TEST_CONSTRAINT,
        TEST_INSTALLED,
        &transport,
    )
    .await
    .expect("prerelease dates are not retained");
    assert_eq!(value.published.get("1.0.0").map(String::as_str), Some("2024-01-02T02:04:05Z"));
    assert_eq!(value.published.len(), 1);
    let bytes = body("2024-01-02T03:04:05Z").replace("2024-01-02T03:04:05.678+01:00", "bad");
    let http = FakeHttp::response(StatusCode::OK, bytes.as_bytes(), HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http);
    assert!(
        lookup_release_dated(
            &online_settings(),
            &identity,
            TEST_CONSTRAINT,
            TEST_INSTALLED,
            &transport
        )
        .await
        .is_err()
    );
}

use std::sync::Mutex;

use providers::release::{
    GoEnv, ReleaseFuture, ReleaseRequest, ReleaseTransport, lookup_installed_license,
    lookup_release,
};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::dependency_insights::{
    DependencyIdentity, DependencyInsightSettings, Ecosystem, ReleaseAvailability,
};

const TEST_CONSTRAINT: &str = "*";
const TEST_INSTALLED: Option<&str> = Some("1.0.0");
const MIN_FIXTURE_POPULATION: usize = 8;
const MIN_PRIVATE_POPULATION: usize = 6;
const MIN_PUBLIC_POPULATION: usize = 2;
const NO_REQUESTS: usize = 0;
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
        network_mode: shared_types::DependencyNetworkMode::Online,
        ..DependencyInsightSettings::default()
    }
}

#[tokio::test]
async fn online_scan_disabled_never_issues_a_request() {
    let transport = FakeTransport::default();
    let settings = DependencyInsightSettings {
        network_mode: shared_types::DependencyNetworkMode::Offline,
        ..DependencyInsightSettings::default()
    };
    for identity in identities() {
        for settings in [settings.clone()] {
            let error = lookup_release(
                &settings,
                &identity,
                TEST_CONSTRAINT,
                TEST_INSTALLED,
                false,
                &transport,
            )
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
            lookup_release(&settings, identity, TEST_CONSTRAINT, TEST_INSTALLED, false, &transport)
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
        lookup_release(&settings, identity, TEST_CONSTRAINT, TEST_INSTALLED, false, &transport)
            .await
            .expect("public request");
    }
    {
        let requests = transport.requests.lock().expect("request log");
        assert_eq!(requests.len(), public.len());
        for ((ecosystem, name), identity) in requests.iter().zip(&public) {
            assert_eq!(*ecosystem, identity.ecosystem);
            assert_eq!(*name, identity.name);
        }
    }
    let directory = tempfile::tempdir().expect("go settings");
    let file = directory.path().join("env");
    std::fs::write(&file, "GOPRIVATE=github.com/acme/*\n").expect("env file");
    let module = DependencyIdentity {
        ecosystem: Ecosystem::Go,
        name: "github.com/acme/core".to_owned(),
        ..public[0].clone()
    };
    let read = |values: &[(&str, &str)]| {
        GoEnv::read(|key| {
            values.iter().find(|(name, _)| *name == key).map(|(_, value)| (*value).to_owned())
        })
    };
    let named = file.to_string_lossy().into_owned();
    let folder = directory.path().to_string_lossy().into_owned();
    let cases = [
        (vec![], false),
        (vec![("GOENV", named.as_str())], true),
        (vec![("GOENV", named.as_str()), ("GOPRIVATE", "example.org")], false),
        (vec![("GOENV", folder.as_str())], true),
        (vec![("GOPROXY", "off")], true),
        (vec![("GOPROXY", "direct")], true),
        (vec![("GOPROXY", "https://proxy.golang.org,direct")], false),
    ];
    assert_eq!(cases.len(), 7);
    for (values, withheld) in cases {
        assert_eq!(read(&values).withholds(&module.name), withheld, "{values:?}");
    }
    let mut http = FakeHttp::response(StatusCode::OK, b"", HeaderMap::new(), None);
    http.go = read(&[("GOENV", named.as_str())]);
    let transport = RegistryReleaseTransport::new(http.clone());
    let refused =
        lookup_release(&settings, &module, "v1.0.0", Some("v1.0.0"), false, &transport).await;
    assert!(refused.is_err());
    assert_eq!(http.requests.lock().expect("requests").len(), NO_REQUESTS);
}

use providers::release::{
    MAX_RELEASE_RESPONSE_BYTES, RegistryReleaseTransport, ReleaseBody, ReleaseHttp,
    ReleaseHttpFuture, ReleaseHttpRequest, ReleaseResponse,
};
use reqwest::header::HeaderMap;
use reqwest::{StatusCode, Url};
use shared_types::dependency_insights::ReleaseState;
use std::collections::VecDeque;
use std::sync::Arc;

#[derive(Clone)]
struct FakeHttp {
    response: Arc<Mutex<VecDeque<ReleaseResponse>>>,
    requests: Arc<Mutex<Vec<(Url, HeaderMap)>>>,
    crates_schedule: Arc<tokio::sync::Mutex<Option<tokio::time::Instant>>>,
    npm_schedule: Arc<tokio::sync::Mutex<Option<tokio::time::Instant>>>,
    go: GoEnv,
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
            response: Arc::new(Mutex::new(VecDeque::from([ReleaseResponse {
                status,
                headers,
                content_length: length,
                body: Box::new(FakeBody(VecDeque::from([bytes.to_vec()]))),
            }]))),
            requests: Arc::new(Mutex::new(Vec::new())),
            crates_schedule: Arc::new(tokio::sync::Mutex::new(None)),
            npm_schedule: Arc::new(tokio::sync::Mutex::new(None)),
            go: GoEnv::default(),
        }
    }
}

impl ReleaseHttp for FakeHttp {
    fn go_env(&self) -> Option<&GoEnv> {
        Some(&self.go)
    }

    fn request_schedule(
        &self,
        ecosystem: Ecosystem,
    ) -> &tokio::sync::Mutex<Option<tokio::time::Instant>> {
        match ecosystem {
            Ecosystem::CratesIo => &self.crates_schedule,
            Ecosystem::Npm
            | Ecosystem::NuGet
            | Ecosystem::PyPi
            | Ecosystem::Go
            | Ecosystem::Maven
            | Ecosystem::Conan
            | Ecosystem::Vcpkg
            | Ecosystem::Other => &self.npm_schedule,
        }
    }

    fn get(&self, request: ReleaseHttpRequest) -> ReleaseHttpFuture<'_, ReleaseResponse> {
        Box::pin(async move {
            self.requests
                .lock()
                .expect("requests")
                .push((request.url().clone(), request.headers().clone()));
            Ok(self.response.lock().expect("response").pop_front().expect("one response"))
        })
    }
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
            false,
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
                    false,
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
        .find(|identity| {
            identity.source.is_public_registry() && identity.ecosystem == Ecosystem::Npm
        })
        .expect("public fixture");
    let http = FakeHttp::response(
        StatusCode::OK,
        b"",
        HeaderMap::new(),
        Some(MAX_RELEASE_RESPONSE_BYTES + 1),
    );
    let transport = RegistryReleaseTransport::new(http);
    assert!(matches!(
        lookup_release(
            &online_settings(),
            &identity,
            TEST_CONSTRAINT,
            TEST_INSTALLED,
            false,
            &transport
        )
        .await
        .expect_err("cap"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleaseResponseOverCap { .. }
        }
    ));
    let http = FakeHttp::response(StatusCode::FOUND, b"", HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http);
    assert!(matches!(
        lookup_release(
            &online_settings(),
            &identity,
            TEST_CONSTRAINT,
            TEST_INSTALLED,
            true,
            &transport
        )
        .await
        .expect_err("redirect"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ReleaseHttpStatusRejected { status: 302, .. }
        }
    ));
    let short = serde_json::to_vec(&serde_json::json!({"name": identity.name, "versions": {
        "1.0.0": {"name": identity.name, "version": "1.0.0"}
    }, "time": {"1.0.0": "2024-01-02T03:04:05Z"}}))
    .expect("short payload");
    let large_string =
        serde_json::to_vec(&serde_json::json!({"readme": "x".repeat(1024 * 1024 + 1)}))
            .expect("large string");
    let many_nodes = serde_json::to_vec(&vec![vec![0; 5_000]; 100]).expect("many nodes");
    let malformed = br#"{"versions": "not releases"}"#.to_vec();
    for (bytes, length, succeeds, expected_requests) in [
        (Vec::new(), Some(MAX_RELEASE_RESPONSE_BYTES + 1), true, 2),
        (large_string, None, true, 2),
        (many_nodes, None, true, 2),
        (malformed, None, false, 1),
    ] {
        let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), length);
        http.response.lock().expect("responses").push_back(ReleaseResponse {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            content_length: None,
            body: Box::new(FakeBody(VecDeque::from([short.clone()]))),
        });
        let result = lookup_release(
            &online_settings(),
            &identity,
            TEST_CONSTRAINT,
            TEST_INSTALLED,
            true,
            &RegistryReleaseTransport::new(http.clone()),
        )
        .await;
        if succeeds {
            let release = result.expect("short metadata");
            assert_eq!(release.latest_stable_overall.as_deref(), Some("1.0.0"));
            assert!(release.latest_release_day.is_none());
            assert!(release.release_days.is_empty());
        } else {
            assert!(result.is_err());
        }
        let requests = http.requests.lock().expect("requests");
        assert_eq!(requests.len(), expected_requests);
        assert_eq!(requests[0].1.get(reqwest::header::ACCEPT).expect("accept"), "application/json");
        if succeeds {
            assert_eq!(
                requests[1].1.get(reqwest::header::ACCEPT).expect("accept"),
                "application/vnd.npm.install-v1+json"
            );
        }
    }
}

const CRATE_PUBLISHED: &str = "2024-01-02T03:04:05Z";
const CRATE_RELEASE_DAY: i64 = 19_724;

fn crate_index(name: &str, releases: &[(&str, bool)]) -> Vec<u8> {
    let records: Vec<String> = releases
        .iter()
        .map(|(version, yanked)| {
            serde_json::json!({
                "name": name, "vers": version, "yanked": yanked, "pubtime": CRATE_PUBLISHED,
            })
            .to_string()
        })
        .collect();
    records.join("\n").into_bytes()
}

#[tokio::test]
async fn wanted_is_the_highest_stable_release_inside_the_range() {
    let identity = identities()
        .into_iter()
        .find(|identity| {
            identity.ecosystem == Ecosystem::CratesIo && identity.source.is_public_registry()
        })
        .expect("crate fixture");
    let releases = [("1.2.0", false), ("1.4.0", false), ("1.3.0", false)];
    let above = [("1.5.0-beta.1", false), ("2.0.0", false)];
    let bytes = crate_index("public_crate", &[&releases[..], &above[..]].concat());
    let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
    let value = lookup_release(
        &online_settings(),
        &identity,
        "^1.0.0",
        TEST_INSTALLED,
        false,
        &RegistryReleaseTransport::new(http),
    )
    .await
    .expect("metadata");
    assert_eq!(value.latest_within_constraint.as_deref(), Some("1.4.0"));
    assert_eq!(value.latest_stable_overall.as_deref(), Some("2.0.0"));
}

#[tokio::test]
async fn crates_metadata_excludes_yanked_and_prerelease_versions() {
    let identity = identities()
        .into_iter()
        .find(|identity| {
            identity.ecosystem == Ecosystem::CratesIo && identity.source.is_public_registry()
        })
        .expect("crate fixture");
    let bytes =
        crate_index("public_crate", &[("2.0.0", true), ("3.0.0-beta.1", false), ("1.2.0", false)]);
    let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
    let transport = RegistryReleaseTransport::new(http.clone());
    let value = lookup_release(
        &online_settings(),
        &identity,
        TEST_CONSTRAINT,
        TEST_INSTALLED,
        false,
        &transport,
    )
    .await
    .expect("metadata");
    assert_eq!(value.latest_stable_overall.as_deref(), Some("1.2.0"));
    assert_eq!(value.latest_release_day, Some(CRATE_RELEASE_DAY));
    let requests = http.requests.lock().expect("requests");
    assert!(!requests.is_empty());
    assert_eq!(requests[0].0.as_str(), "https://index.crates.io/pu/bl/public_crate");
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
        lookup_release(
            &online_settings(),
            &identity,
            TEST_CONSTRAINT,
            TEST_INSTALLED,
            false,
            &transport
        )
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
        lookup_release(
            &online_settings(),
            &identity,
            TEST_CONSTRAINT,
            TEST_INSTALLED,
            false,
            &transport
        )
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
        lookup_release(
            &online_settings(),
            &identity,
            TEST_CONSTRAINT,
            TEST_INSTALLED,
            false,
            &transport
        )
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
            serde_json::to_vec(&serde_json::json!({"name": identity.name, "versions": versions}))
                .expect("release JSON")
        }
        Ecosystem::CratesIo => {
            let releases: Vec<_> =
                RELEASE_CANDIDATES.iter().map(|version| (*version, false)).collect();
            assert!(releases.len() >= MIN_RELEASE_CANDIDATES);
            crate_index(&identity.name, &releases)
        }
        Ecosystem::NuGet
        | Ecosystem::PyPi
        | Ecosystem::Go
        | Ecosystem::Maven
        | Ecosystem::Conan
        | Ecosystem::Vcpkg
        | Ecosystem::Other => panic!("no release fixture"),
    };
    (identity, payload)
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
    for (index, (constraint, expected)) in cases.into_iter().enumerate() {
        let include_release_times = index % 2 == 0;
        let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
        let value = lookup_release(
            &online_settings(),
            &identity,
            constraint,
            TEST_INSTALLED,
            include_release_times,
            &RegistryReleaseTransport::new(http.clone()),
        )
        .await
        .expect("npm range");
        assert_eq!(value.latest_within_constraint.as_deref(), expected, "{constraint}");
        assert_eq!(value.latest_stable_overall.as_deref(), Some("2.0.0"));
        assert_eq!(value.state, ReleaseState::Known);
        assert!(value.major_upgrade);
        let requests = http.requests.lock().expect("requests");
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].1.get(reqwest::header::ACCEPT).expect("accept"),
            if include_release_times {
                "application/json"
            } else {
                "application/vnd.npm.install-v1+json"
            }
        );
        observed += requests.len();
    }
    assert!(observed >= MIN_RANGE_CASES);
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
            let bytes = match ecosystem {
                Ecosystem::Npm => {
                    serde_json::to_vec(&serde_json::json!({"name": identity.name, "versions": {
                        (latest): {"name": identity.name, "version": latest}
                    }}))
                    .expect("payload")
                }
                Ecosystem::CratesIo => crate_index(&identity.name, &[(latest, false)]),
                Ecosystem::NuGet
                | Ecosystem::PyPi
                | Ecosystem::Go
                | Ecosystem::Maven
                | Ecosystem::Conan
                | Ecosystem::Vcpkg
                | Ecosystem::Other => panic!("no release fixture"),
            };
            let http = FakeHttp::response(StatusCode::OK, &bytes, HeaderMap::new(), None);
            let result = lookup_release(
                &online_settings(),
                &identity,
                TEST_CONSTRAINT,
                Some(installed),
                false,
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
async fn pypi_takes_the_licence_field_when_there_is_no_expression() {
    let identity = DependencyIdentity {
        ecosystem: Ecosystem::PyPi,
        name: "requests".to_owned(),
        ..release_fixture(Ecosystem::Npm).0
    };
    let long = "permission ".repeat(40);
    let cases = [
        (None, Some("Apache-2.0"), Some("Apache-2.0")),
        (None, Some("Apache 2.0"), Some("Apache 2.0")),
        (Some("MIT"), Some("BSD"), Some("MIT")),
        (None, Some(long.as_str()), None),
        (None, Some("line one\nline two"), None),
        (None, Some("UNKNOWN"), None),
        (None, None, None),
    ];
    let mit = "License :: OSI Approved :: MIT License";
    let gpl = "License :: OSI Approved :: GNU General Public License v3 or later (GPLv3+)";
    let bsd = "License :: OSI Approved :: BSD License";
    let parent = "License :: OSI Approved";
    let classified: [(Option<&str>, &[&str], Option<&str>); 6] = [
        (None, &["Programming Language :: Python", parent, mit], Some("MIT")),
        (Some(long.as_str()), &[gpl], Some("GPL-3.0-or-later")),
        (Some("Apache 2.0"), &[mit], Some("Apache 2.0")),
        (None, &[bsd], None),
        (None, &[mit, gpl], None),
        (None, &[mit, bsd], None),
    ];
    let cases = cases
        .map(|(expression, free, expected)| (expression, free, Vec::new(), expected))
        .into_iter()
        .chain(classified.map(|(free, list, expected)| (None, free, list.to_vec(), expected)));
    let mut observed = 0;
    for (expression, free, classifiers, expected) in cases {
        let payload = serde_json::to_vec(&serde_json::json!({
            "info": {"name": "requests", "version": "1.0.0",
                     "license_expression": expression, "license": free,
                     "classifiers": classifiers},
            "releases": {"1.0.0": [{"yanked": false}]}
        }))
        .expect("payload");
        let http = FakeHttp::response(StatusCode::OK, &payload, HeaderMap::new(), None);
        let value = lookup_release(
            &online_settings(),
            &identity,
            "",
            TEST_INSTALLED,
            false,
            &RegistryReleaseTransport::new(http),
        )
        .await
        .expect("pypi release");
        assert_eq!(value.license.as_deref(), expected, "{free:?}");
        observed += 1;
    }
    assert_eq!(observed, 13);
}

#[tokio::test]
async fn the_installed_version_licence_is_read_from_its_own_document() {
    let python = serde_json::to_vec(&serde_json::json!({
        "info": {"name": "demo", "version": "1.2.0", "license": "Apache-2.0"}
    }))
    .expect("payload");
    let child = b"<project><parent><groupId>org.example</groupId>\
        <artifactId>parent</artifactId><version>7</version></parent>\
        <artifactId>demo</artifactId></project>";
    let parent = b"<project><artifactId>parent</artifactId>\
        <licenses><license><name>MIT</name></license></licenses></project>";
    let hostile = b"<!DOCTYPE project [<!ENTITY a SYSTEM \"file:///etc/passwd\">]>\
        <project><artifactId>demo</artifactId></project>";
    type Case<'a> = (Ecosystem, &'a str, Vec<&'a [u8]>, Option<&'a str>, &'a [&'a str]);
    let cases: [Case<'_>; 2] = [
        (
            Ecosystem::PyPi,
            "demo",
            vec![python.as_slice()],
            Some("Apache-2.0"),
            &["/pypi/demo/1.2.0/json"],
        ),
        (
            Ecosystem::Maven,
            "org.example:demo",
            vec![child.as_slice(), parent.as_slice()],
            Some("MIT"),
            &[
                "/maven2/org/example/demo/1.2.0/demo-1.2.0.pom",
                "/maven2/org/example/parent/7/parent-7.pom",
            ],
        ),
    ];
    let identity = |ecosystem, name: &str| DependencyIdentity {
        ecosystem,
        name: name.to_owned(),
        ..release_fixture(Ecosystem::Npm).0
    };
    let mut observed = 0;
    for (ecosystem, name, documents, expected, paths) in cases {
        let http = FakeHttp::response(StatusCode::OK, documents[0], HeaderMap::new(), None);
        for document in &documents[1..] {
            let next = FakeHttp::response(StatusCode::OK, document, HeaderMap::new(), None);
            let queued = next.response.lock().expect("response").pop_front().expect("one");
            http.response.lock().expect("response").push_back(queued);
        }
        let value = lookup_installed_license(
            &online_settings(),
            &identity(ecosystem, name),
            "1.2.0",
            &RegistryReleaseTransport::new(http.clone()),
        )
        .await
        .expect("licence");
        assert_eq!(value.license.as_deref(), expected);
        let requests = http.requests.lock().expect("requests");
        assert_eq!(requests.iter().map(|(url, _)| url.path()).collect::<Vec<_>>(), paths);
        observed += 1;
    }
    assert_eq!(observed, 2);
    let http = FakeHttp::response(StatusCode::OK, hostile, HeaderMap::new(), None);
    let refused = lookup_installed_license(
        &online_settings(),
        &identity(Ecosystem::Maven, "org.example:demo"),
        "1.2.0",
        &RegistryReleaseTransport::new(http),
    )
    .await;
    assert!(refused.is_err());
}

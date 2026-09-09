use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::validators::{
    RequestKey, ValidatorCache, Validators, MAX_CACHED_VALIDATORS, MAX_REQUEST_KEY_BYTES,
    MAX_VALIDATOR_BYTES,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, IF_MODIFIED_SINCE, IF_NONE_MATCH};
use reqwest::{Method, StatusCode, Url};

const ETAG_VALUE: &str = "W/\"9c2f1d\"";
const LAST_MODIFIED_VALUE: &str = "Wed, 21 Oct 2015 07:28:00 GMT";

fn scope(account: &str) -> AccountScope {
    AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitHub,
            Deployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse("https://github.com").unwrap(),
        ),
        AccountId::new(account).unwrap(),
    )
}

fn key(path: &str) -> RequestKey {
    RequestKey::new(
        &scope("42"),
        &Method::GET,
        &Url::parse(&format!("https://api.github.com{path}")).unwrap(),
    )
    .unwrap()
}

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    map
}

fn both() -> HeaderMap {
    headers(&[("etag", ETAG_VALUE), ("last-modified", LAST_MODIFIED_VALUE)])
}

#[test]
fn a_hostile_validator_is_never_cached() {
    let oversized = "a".repeat(MAX_VALIDATOR_BYTES + 1);
    let hostile: Vec<HeaderMap> = vec![
        headers(&[("etag", "*")]),
        headers(&[("etag", "")]),
        headers(&[("etag", "   ")]),
        headers(&[("etag", &oversized)]),
        headers(&[("last-modified", "*")]),
        headers(&[("last-modified", "")]),
        HeaderMap::new(),
    ];
    assert!(hostile.len() >= 7, "hostile validator population is {}", hostile.len());
    let cached: Vec<usize> = hostile
        .iter()
        .enumerate()
        .filter(|(_, map)| Validators::from_headers(map).is_some())
        .map(|(index, _)| index)
        .collect();
    assert!(cached.is_empty(), "hostile validators accepted at {cached:?}");
}

#[test]
fn a_usable_validator_is_kept_verbatim() {
    let validators = Validators::from_headers(&both()).expect("both validators must be accepted");
    assert_eq!(validators.etag(), Some(ETAG_VALUE));
    assert_eq!(validators.last_modified(), Some(LAST_MODIFIED_VALUE));
    let mut request = HeaderMap::new();
    validators.apply(&mut request).unwrap();
    assert_eq!(request.get(IF_NONE_MATCH).map(HeaderValue::as_bytes), Some(ETAG_VALUE.as_bytes()));
    assert_eq!(
        request.get(IF_MODIFIED_SINCE).map(HeaderValue::as_bytes),
        Some(LAST_MODIFIED_VALUE.as_bytes())
    );
    assert_eq!(request.len(), 2);
}

#[test]
fn an_error_response_forgets_a_previously_cached_validator() {
    let cache = ValidatorCache::new().unwrap();
    let entry = key("/repos/acme/widget");
    assert!(cache.remember(&entry, StatusCode::OK, &both()).unwrap());
    assert!(cache.lookup(&entry).unwrap().is_some());
    let failures = [
        StatusCode::UNAUTHORIZED,
        StatusCode::FORBIDDEN,
        StatusCode::NOT_FOUND,
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::BAD_GATEWAY,
    ];
    assert!(failures.len() >= 6, "failure status population is {}", failures.len());
    for status in failures {
        cache.remember(&entry, StatusCode::OK, &both()).unwrap();
        assert!(!cache.remember(&entry, status, &both()).unwrap(), "{status} cached a validator");
        assert!(cache.lookup(&entry).unwrap().is_none(), "{status} left a validator behind");
    }
}

#[test]
fn a_not_modified_response_without_validators_keeps_the_cached_entry() {
    let cache = ValidatorCache::new().unwrap();
    let entry = key("/repos/acme/widget");
    assert!(cache.remember(&entry, StatusCode::OK, &both()).unwrap());
    assert!(cache.remember(&entry, StatusCode::NOT_MODIFIED, &HeaderMap::new()).unwrap());
    let kept = cache.lookup(&entry).unwrap().expect("the entry must survive a bare 304");
    assert_eq!(kept.etag(), Some(ETAG_VALUE));
}

#[test]
fn a_not_modified_response_with_a_new_validator_replaces_the_cached_entry() {
    let cache = ValidatorCache::new().unwrap();
    let entry = key("/repos/acme/widget");
    cache.remember(&entry, StatusCode::OK, &both()).unwrap();
    let rotated = headers(&[("etag", "W/\"rotated\"")]);
    assert!(cache.remember(&entry, StatusCode::NOT_MODIFIED, &rotated).unwrap());
    let kept = cache.lookup(&entry).unwrap().expect("the rotated entry must be cached");
    assert_eq!(kept.etag(), Some("W/\"rotated\""));
    assert_eq!(kept.last_modified(), None);
}

#[test]
fn a_bare_not_modified_on_an_unknown_key_caches_nothing() {
    let cache = ValidatorCache::new().unwrap();
    let entry = key("/repos/acme/unknown");
    assert!(!cache.remember(&entry, StatusCode::NOT_MODIFIED, &HeaderMap::new()).unwrap());
    assert!(cache.lookup(&entry).unwrap().is_none());
    assert!(cache.is_empty().unwrap());
}

#[test]
fn a_success_without_validators_forgets_the_cached_entry() {
    let cache = ValidatorCache::new().unwrap();
    let entry = key("/repos/acme/widget");
    cache.remember(&entry, StatusCode::OK, &both()).unwrap();
    assert!(!cache.remember(&entry, StatusCode::OK, &HeaderMap::new()).unwrap());
    assert!(cache.lookup(&entry).unwrap().is_none());
}

#[test]
fn forgetting_an_entry_removes_it() {
    let cache = ValidatorCache::new().unwrap();
    let entry = key("/repos/acme/widget");
    cache.remember(&entry, StatusCode::OK, &both()).unwrap();
    assert_eq!(cache.len().unwrap(), 1);
    cache.forget(&entry).unwrap();
    assert_eq!(cache.len().unwrap(), 0);
    assert!(cache.is_empty().unwrap());
}

#[test]
fn the_cache_never_grows_past_its_capacity() {
    let capacity = 4;
    let cache = ValidatorCache::with_capacity(capacity).unwrap();
    let overflow = capacity + 3;
    for index in 0..overflow {
        cache.remember(&key(&format!("/repos/acme/{index}")), StatusCode::OK, &both()).unwrap();
    }
    assert!(overflow > capacity);
    assert_eq!(cache.capacity().unwrap(), capacity);
    assert_eq!(cache.len().unwrap(), capacity);
    assert!(cache.lookup(&key("/repos/acme/0")).unwrap().is_none());
    assert!(cache.lookup(&key(&format!("/repos/acme/{}", overflow - 1))).unwrap().is_some());
}

#[test]
fn an_oversized_cache_capacity_is_refused() {
    assert!(ValidatorCache::with_capacity(MAX_CACHED_VALIDATORS + 1).is_err());
    assert!(ValidatorCache::with_capacity(0).is_err());
    assert!(ValidatorCache::with_capacity(MAX_CACHED_VALIDATORS).is_ok());
}

#[test]
fn a_request_key_separates_scope_method_and_url() {
    let url = Url::parse("https://api.github.com/repos/acme/widget").unwrap();
    let first = RequestKey::new(&scope("1"), &Method::GET, &url).unwrap();
    let second = RequestKey::new(&scope("2"), &Method::GET, &url).unwrap();
    let third = RequestKey::new(&scope("1"), &Method::HEAD, &url).unwrap();
    let fourth = RequestKey::new(
        &scope("1"),
        &Method::GET,
        &Url::parse("https://api.github.com/repos/acme/widget?page=2").unwrap(),
    )
    .unwrap();
    let keys = [first, second, third, fourth];
    assert!(keys.len() >= 4, "request key population is {}", keys.len());
    let mut distinct: Vec<&str> = keys.iter().map(RequestKey::as_str).collect();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), keys.len(), "request keys collided: {distinct:?}");
}

#[test]
fn an_oversized_request_key_is_refused() {
    let long = "a".repeat(MAX_REQUEST_KEY_BYTES);
    let url = Url::parse(&format!("https://api.github.com/{long}")).unwrap();
    assert!(RequestKey::new(&scope("1"), &Method::GET, &url).is_err());
}

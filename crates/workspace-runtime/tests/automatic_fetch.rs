use shared_errors::{Error, TransportCause};
use shared_types::automatic_fetch::{AutomaticFetchSettings, FetchInterval, FetchScope};
use std::path::PathBuf;
use workspace_runtime::automatic_fetch::NetworkMetering::{Metered, NotMetered, Unknown};
use workspace_runtime::automatic_fetch::{
    FETCH_SPREAD_SECONDS, MAX_BACKOFF_SECONDS, RemoteFetchState, next_fetch,
};

fn fixture(
    count: usize,
) -> (AutomaticFetchSettings, Vec<(PathBuf, String, RemoteFetchState)>, Vec<PathBuf>) {
    let tabs: Vec<_> = (0..count).map(|index| PathBuf::from(format!("/repo/{index}"))).collect();
    let remotes = tabs
        .iter()
        .map(|path| (path.clone(), "origin".to_owned(), RemoteFetchState::default()))
        .collect();
    (AutomaticFetchSettings { scope: FetchScope::All, ..Default::default() }, remotes, tabs)
}

#[test]
fn metering_only_blocks_known_metered_connections() {
    let (settings, remotes, tabs) = fixture(1);
    let now = 86_400;
    assert!(!remotes.is_empty());
    assert_eq!(next_fetch(now, Metered, &settings, &remotes, None, &tabs), None);
    assert_eq!(next_fetch(now, NotMetered, &settings, &remotes, None, &tabs), Some(0));
    assert_eq!(next_fetch(now, Unknown, &settings, &remotes, None, &tabs), Some(0));
    assert_eq!(remotes[0].2.failures, 0);
    assert_eq!(remotes[0].2.last_start, None);
}

#[test]
fn sleep_catch_up() {
    let (settings, mut remotes, tabs) = fixture(1);
    let wake = 86_400;
    remotes[0].2.last_success = Some(0);
    assert_eq!(next_fetch(wake, Unknown, &settings, &remotes, None, &tabs), Some(0));
    remotes[0].2.last_start = Some(wake);
    remotes[0].2.finish(wake, Ok(()));
    assert_eq!(
        next_fetch(wake + FETCH_SPREAD_SECONDS, Unknown, &settings, &remotes, None, &tabs),
        None
    );
    assert_eq!(
        next_fetch(wake + settings.interval.seconds(), Unknown, &settings, &remotes, None, &tabs),
        Some(0)
    );
}

#[test]
fn remote_backoff_and_auth() {
    let (settings, mut remotes, tabs) = fixture(2);
    let interval = settings.interval.seconds();
    let auth = Error::MissingCredential { host: "host".to_owned(), username: None };
    remotes[0].2.finish(0, Err(&auth));
    assert_eq!(next_fetch(0, Unknown, &settings, &remotes, None, &tabs), Some(1));
    let network = Error::Transport {
        host: "host".to_owned(),
        username: None,
        cause: TransportCause::Unreachable,
    };
    remotes[1].2.finish(0, Err(&network));
    assert_eq!(next_fetch(interval, Unknown, &settings, &remotes, None, &tabs), None);
    assert_eq!(next_fetch(interval * 2, Unknown, &settings, &remotes, None, &tabs), Some(1));
    remotes[1].2.finish(interval * 2, Err(&network));
    assert_eq!(next_fetch(interval * 5, Unknown, &settings, &remotes, None, &tabs), None);
    remotes[0].2.finish(interval, Ok(()));
    assert!(!remotes[0].2.blocked);
    assert_eq!(next_fetch(interval * 2, Unknown, &settings, &remotes, None, &tabs), Some(0));
}

#[test]
fn backoff_caps_at_one_hour() {
    let (mut settings, mut remotes, tabs) = fixture(1);
    settings.interval = FetchInterval::Five;
    remotes[0].2.failures = 20;
    remotes[0].2.last_failure = Some(0);
    assert_eq!(
        next_fetch(MAX_BACKOFF_SECONDS - 1, Unknown, &settings, &remotes, None, &tabs),
        None
    );
    assert_eq!(next_fetch(MAX_BACKOFF_SECONDS, Unknown, &settings, &remotes, None, &tabs), Some(0));
}

#[test]
fn spread_twenty_tabs() {
    let (settings, mut remotes, tabs) = fixture(20);
    assert_eq!(remotes.len(), tabs.len());
    assert!(!remotes.is_empty());
    assert_eq!(next_fetch(0, Unknown, &settings, &remotes, None, &tabs), Some(0));
    remotes[0].2.last_start = Some(0);
    remotes[0].2.running = true;
    assert_eq!(next_fetch(0, Unknown, &settings, &remotes, None, &tabs), None);
    assert_eq!(
        next_fetch(FETCH_SPREAD_SECONDS, Unknown, &settings, &remotes, None, &tabs),
        Some(1)
    );
    remotes[1].2.running = true;
    assert_eq!(
        next_fetch(FETCH_SPREAD_SECONDS * 2, Unknown, &settings, &remotes, None, &tabs),
        None
    );
}

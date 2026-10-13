use shared_types::{TrackerConnection, TrackerSource, validate_tracker_connection};

fn connection(base_url: &str) -> TrackerConnection {
    TrackerConnection {
        connection_id: "tracker-1".to_owned(),
        base_url: base_url.to_owned(),
        label: "Work tracker".to_owned(),
        source: TrackerSource::YouTrack,
    }
}

#[test]
fn canonicalizes_context_paths_for_both_connection_consumers() {
    let base = validate_tracker_connection(&connection("https://TRACKER.example:443/youtrack"))
        .expect("valid tracker URL");
    assert_eq!(base.as_str(), "https://tracker.example/youtrack/");
}

#[test]
fn rejects_whitespace_and_path_smuggling_in_connection_urls() {
    let invalid_bases = [
        "https://tracker.example/one two",
        "https://tracker.example/a/../b/",
        "https://tracker.example/one//two/",
        "https://tracker.example/%2e%2e/admin",
    ];
    let mut exercised = 0;
    for base in invalid_bases {
        assert!(validate_tracker_connection(&connection(base)).is_err(), "{base}");
        exercised += 1;
    }
    assert_eq!(exercised, invalid_bases.len());
}

#[test]
fn normalized_tracker_url_obeys_the_length_limit() {
    const URL_LIMIT: usize = 2048;
    let prefix = "https://tracker.example/";
    let path = "x".repeat(URL_LIMIT - prefix.len());
    let base_url = format!("{prefix}{path}");
    assert_eq!(base_url.len(), URL_LIMIT);
    assert!(validate_tracker_connection(&connection(&base_url)).is_err());
}

#[test]
fn jira_connections_require_an_atlassian_site() {
    let mut value = connection("https://tracker.example/");
    value.source = TrackerSource::Jira;
    assert!(validate_tracker_connection(&value).is_err());
    value.base_url = "https://fixture.atlassian.net/".to_owned();
    assert!(validate_tracker_connection(&value).is_ok());
}

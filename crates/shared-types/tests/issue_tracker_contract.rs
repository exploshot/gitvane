use serde_json::json;
use shared_types::{RepositoryTrackerBinding, TrackerConnection};

#[test]
fn nonsecret_connection_and_repository_bindings_round_trip_and_reject_tokens() {
    let connection = json!({
        "connectionId": "tracker-1", "baseUrl": "https://tracker.example/youtrack/", "label": "Work", "source": "youTrack"
    });
    let decoded: TrackerConnection = serde_json::from_value(connection.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), connection);
    let mut with_secret = connection;
    with_secret["token"] = json!("must-not-be-persisted");
    assert!(serde_json::from_value::<TrackerConnection>(with_secret).is_err());

    let binding = json!({
        "repositoryPath": "/repositories/project", "connectionId": "tracker-1",
        "prefixes": ["PROJ", "PROJECT_KEY"]
    });
    let decoded: RepositoryTrackerBinding = serde_json::from_value(binding.clone()).unwrap();
    assert_eq!(decoded.prefixes.len(), 2);
    assert_eq!(serde_json::to_value(decoded).unwrap(), binding);
}

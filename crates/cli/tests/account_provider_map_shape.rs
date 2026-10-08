use gitvane_cli::commands::account::provider_map_output;
use gitvane_cli::reply::Reply;
use serde_json::{Value, json};
use shared_types::provider::ProviderRepository;
use shared_types::{MappedProviderRepository, StaleRemoteUrl};

const CONNECTION_ID: &str = "gitlab|https://gitlab.com|1";
const REMOTE_ID: &str = "42";
const OLD_PATH: &str = "example/old-name";
const NEW_PATH: &str = "example/new-name";
const WEB_URL: &str = "https://gitlab.com/example/new-name";
const COMMAND: &str = "account.provider.map";

fn mapped(stale_remote_url: Option<StaleRemoteUrl>) -> MappedProviderRepository {
    MappedProviderRepository {
        repository: ProviderRepository {
            connection_id: CONNECTION_ID.to_owned(),
            remote_id: REMOTE_ID.to_owned(),
            full_path: NEW_PATH.to_owned(),
            web_url: WEB_URL.to_owned(),
            can_write: false,
        },
        stale_remote_url,
    }
}

fn reply_json(mapped: &MappedProviderRepository) -> Value {
    let output = provider_map_output(mapped).unwrap();
    serde_json::from_str(&Reply::from_output(&output).to_json().unwrap()).unwrap()
}

#[test]
fn a_renamed_project_maps_to_its_current_path_with_the_stale_remote_hint() {
    let json = reply_json(&mapped(Some(StaleRemoteUrl {
        remote_full_path: OLD_PATH.to_owned(),
        current_full_path: NEW_PATH.to_owned(),
    })));

    assert_eq!(json["status"], "success");
    assert_eq!(json["command"], COMMAND);
    assert_eq!(
        json["result"],
        json!({
            "repository": {
                "connectionId": CONNECTION_ID,
                "remoteId": REMOTE_ID,
                "fullPath": NEW_PATH,
                "webUrl": WEB_URL,
                "canWrite": false,
            },
            "staleRemoteUrl": {
                "remoteFullPath": OLD_PATH,
                "currentFullPath": NEW_PATH,
            },
        })
    );
}

#[test]
fn an_unrenamed_project_maps_without_a_stale_remote_hint() {
    let json = reply_json(&mapped(None));

    let result = json["result"].as_object().unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(json["result"]["repository"]["fullPath"], NEW_PATH);
    assert!(!result.contains_key("staleRemoteUrl"));
}

#[test]
fn the_text_rendering_names_the_current_path_and_the_stale_remote() {
    let output = provider_map_output(&mapped(Some(StaleRemoteUrl {
        remote_full_path: OLD_PATH.to_owned(),
        current_full_path: NEW_PATH.to_owned(),
    })))
    .unwrap();

    let text = &output.text;
    assert!(text.contains(NEW_PATH), "{text}");
    assert!(text.contains(OLD_PATH), "{text}");
}

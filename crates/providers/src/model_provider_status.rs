use std::time::Duration;

const ENDPOINT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

pub async fn endpoint_reachable(url: &str) -> bool {
    let client = reqwest::Client::new();
    client.get(url).timeout(ENDPOINT_PROBE_TIMEOUT).send().await.is_ok()
}

use std::time::Duration;

use reqwest::{Client, StatusCode, Url, redirect::Policy};
use shared_types::preview::PreviewRouteAvailability;

const PREVIEW_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const PREVIEW_LOOPBACK_HOST: &str = "127.0.0.1";

pub fn preview_route_status(status: StatusCode) -> PreviewRouteAvailability {
    if status.is_success() {
        PreviewRouteAvailability::Available
    } else if status == StatusCode::NOT_FOUND {
        PreviewRouteAvailability::Absent
    } else {
        PreviewRouteAvailability::Unavailable
    }
}

pub async fn probe_preview_route(raw: &str) -> PreviewRouteAvailability {
    let Ok(url) = Url::parse(raw) else { return PreviewRouteAvailability::Unavailable };
    if url.scheme() != "http"
        || url.host_str() != Some(PREVIEW_LOOPBACK_HOST)
        || url.port().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return PreviewRouteAvailability::Unavailable;
    }
    let Ok(client) = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(PREVIEW_PROBE_TIMEOUT)
        .build()
    else {
        return PreviewRouteAvailability::Unavailable;
    };
    match client.get(url).send().await {
        Ok(response) => preview_route_status(response.status()),
        Err(_) => PreviewRouteAvailability::Unavailable,
    }
}

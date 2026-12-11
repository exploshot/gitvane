use shared_types::preview::PreviewRouteAvailability;
use shared_types::preview::validate_preview_route;
use std::net::IpAddr;
use std::time::Duration;

const HTTP_SUCCESS_START: u16 = 200;
const HTTP_CLIENT_ERROR_START: u16 = 400;
const HTTP_NOT_FOUND: u16 = 404;
const HTTP_GONE: u16 = 410;
const PREVIEW_ROUTE_TIMEOUT: Duration = Duration::from_secs(3);

pub async fn probe_preview_route(endpoint: &str, route: &str) -> PreviewRouteAvailability {
    if validate_preview_route(route).is_err() {
        return PreviewRouteAvailability::Unavailable;
    }
    let Ok(mut url) = reqwest::Url::parse(endpoint) else {
        return PreviewRouteAvailability::Unavailable;
    };
    let loopback = matches!(
        url.host_str().and_then(|host| host.parse::<IpAddr>().ok()),
        Some(ip) if ip.is_loopback()
    );
    if url.scheme() != "http"
        || !loopback
        || url.port().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return PreviewRouteAvailability::Unavailable;
    }
    url.set_path(route);
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(PREVIEW_ROUTE_TIMEOUT)
        .build()
    else {
        return PreviewRouteAvailability::Unavailable;
    };
    match client.get(url).send().await {
        Ok(response) => preview_route_status(response.status().as_u16()),
        Err(_) => PreviewRouteAvailability::Unavailable,
    }
}

pub fn preview_route_status(status: u16) -> PreviewRouteAvailability {
    if (HTTP_SUCCESS_START..HTTP_CLIENT_ERROR_START).contains(&status) {
        PreviewRouteAvailability::Available
    } else if status == HTTP_NOT_FOUND || status == HTTP_GONE {
        PreviewRouteAvailability::NotFoundByProbe
    } else {
        PreviewRouteAvailability::Unknown
    }
}

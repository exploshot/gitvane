use providers::preview_route::{preview_route_status, probe_preview_route};
use reqwest::StatusCode;
use shared_types::preview::PreviewRouteAvailability;

#[test]
fn preview_route_status_distinguishes_missing_from_unavailable() {
    assert_eq!(preview_route_status(StatusCode::OK), PreviewRouteAvailability::Available);
    assert_eq!(preview_route_status(StatusCode::NOT_FOUND), PreviewRouteAvailability::Absent);
    assert_eq!(
        preview_route_status(StatusCode::SERVICE_UNAVAILABLE),
        PreviewRouteAvailability::Unavailable
    );
}

#[tokio::test]
async fn preview_route_probe_refuses_non_loopback_addresses() {
    assert_eq!(
        probe_preview_route("http://example.com:3000/private").await,
        PreviewRouteAvailability::Unavailable
    );
}

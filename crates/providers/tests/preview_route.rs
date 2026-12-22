use providers::preview_route::probe_preview_route;
use shared_types::preview::PreviewRouteAvailability;

#[tokio::test]
async fn preview_route_probe_refuses_non_loopback_endpoint() {
    let availability = probe_preview_route("http://192.0.2.1:80", "/health").await;
    assert_eq!(availability, PreviewRouteAvailability::Unavailable);
}

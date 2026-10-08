use providers::preview_route::preview_route_status;
use shared_types::preview::PreviewRouteAvailability;

#[test]
fn preview_route_status_reports_unauthenticated_not_found_as_advisory() {
    assert_eq!(preview_route_status(200), PreviewRouteAvailability::Available);
    assert_eq!(preview_route_status(204), PreviewRouteAvailability::Available);
    assert_eq!(preview_route_status(302), PreviewRouteAvailability::Available);
    assert_eq!(preview_route_status(308), PreviewRouteAvailability::Available);
    assert_eq!(preview_route_status(404), PreviewRouteAvailability::NotFoundByProbe);
    assert_eq!(preview_route_status(410), PreviewRouteAvailability::NotFoundByProbe);
    assert_eq!(preview_route_status(401), PreviewRouteAvailability::Unknown);
    assert_eq!(preview_route_status(403), PreviewRouteAvailability::Unknown);
    assert_eq!(preview_route_status(500), PreviewRouteAvailability::Unknown);
    assert_eq!(preview_route_status(503), PreviewRouteAvailability::Unknown);
}

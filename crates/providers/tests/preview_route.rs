use providers::preview_route::{preview_route_navigable, preview_route_status};
use shared_types::preview::PreviewRouteAvailability;

#[test]
fn preview_route_status_distinguishes_absence_from_uncertainty() {
    assert_eq!(preview_route_status(200), PreviewRouteAvailability::Available);
    assert_eq!(preview_route_status(204), PreviewRouteAvailability::Available);
    assert_eq!(preview_route_status(302), PreviewRouteAvailability::Available);
    assert_eq!(preview_route_status(308), PreviewRouteAvailability::Available);
    assert_eq!(preview_route_status(404), PreviewRouteAvailability::Absent);
    assert_eq!(preview_route_status(410), PreviewRouteAvailability::Absent);
    assert_eq!(preview_route_status(401), PreviewRouteAvailability::Unknown);
    assert_eq!(preview_route_status(403), PreviewRouteAvailability::Unknown);
    assert_eq!(preview_route_status(500), PreviewRouteAvailability::Unknown);
    assert_eq!(preview_route_status(503), PreviewRouteAvailability::Unknown);
}

#[test]
fn uncertain_routes_remain_navigable() {
    assert!(preview_route_navigable(PreviewRouteAvailability::Available));
    assert!(preview_route_navigable(PreviewRouteAvailability::Unknown));
    assert!(!preview_route_navigable(PreviewRouteAvailability::Absent));
    assert!(!preview_route_navigable(PreviewRouteAvailability::Unavailable));
}

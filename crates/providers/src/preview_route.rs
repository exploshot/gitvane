use shared_types::preview::PreviewRouteAvailability;

const HTTP_SUCCESS_START: u16 = 200;
const HTTP_CLIENT_ERROR_START: u16 = 400;
const HTTP_NOT_FOUND: u16 = 404;
const HTTP_GONE: u16 = 410;

pub fn preview_route_status(status: u16) -> PreviewRouteAvailability {
    if (HTTP_SUCCESS_START..HTTP_CLIENT_ERROR_START).contains(&status) {
        PreviewRouteAvailability::Available
    } else if status == HTTP_NOT_FOUND || status == HTTP_GONE {
        PreviewRouteAvailability::Absent
    } else {
        PreviewRouteAvailability::Unknown
    }
}

pub fn preview_route_navigable(availability: PreviewRouteAvailability) -> bool {
    matches!(availability, PreviewRouteAvailability::Available | PreviewRouteAvailability::Unknown)
}

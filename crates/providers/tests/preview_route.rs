use providers::preview_route::{preview_route_status, probe_preview_route};
use shared_types::preview::PreviewRouteAvailability;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

const NOT_FOUND_RESPONSE: &[u8] =
    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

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

#[tokio::test]
async fn preview_route_probe_maps_live_loopback_response() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = listener.local_addr().expect("address");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("connection");
        let mut request_line = String::new();
        BufReader::new(&mut stream).read_line(&mut request_line).expect("request");
        assert!(request_line.starts_with("GET /health "));
        stream.write_all(NOT_FOUND_RESPONSE).expect("response");
    });
    let availability = probe_preview_route(&format!("http://{address}"), "/health").await;
    server.join().expect("server");
    assert_eq!(availability, PreviewRouteAvailability::NotFoundByProbe);
}

#[tokio::test]
async fn preview_route_probe_refuses_non_loopback_endpoint() {
    let availability = probe_preview_route("http://192.0.2.1:80", "/health").await;
    assert_eq!(availability, PreviewRouteAvailability::Unavailable);
}

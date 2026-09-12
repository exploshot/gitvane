use super::{read_body, MAX_RESPONSE_BYTES};
use shared_types::TrackerUnavailableReason;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

async fn response(body: Vec<u8>, chunked: bool) -> (reqwest::Response, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
        socket.set_write_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
        let mut request = [0_u8; 4096];
        assert!(socket.read(&mut request).unwrap() > 0);
        if chunked {
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            write!(socket, "{:x}\r\n", body.len()).unwrap();
            let _closed_by_size_limit = socket.write_all(&body);
            let _closed_by_size_limit = socket.write_all(b"\r\n0\r\n\r\n");
        } else {
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            let _closed_by_size_limit = socket.write_all(&body);
        }
    });
    let response = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(3))
        .build()
        .unwrap()
        .get(format!("http://{address}/"))
        .send()
        .await
        .unwrap();
    (response, server)
}

#[tokio::test]
async fn bounded_reader_parses_real_http_json_and_rejects_malformed_json() {
    let (received, server) = response(br#"{"resolved":null}"#.to_vec(), false).await;
    assert_eq!(read_body(received).await.unwrap(), serde_json::json!({"resolved": null}));
    server.join().unwrap();
    let (received, server) = response(b"not JSON".to_vec(), false).await;
    assert_eq!(read_body(received).await.unwrap_err(), TrackerUnavailableReason::InvalidResponse);
    server.join().unwrap();
}

#[tokio::test]
async fn bounded_reader_rejects_declared_and_chunked_oversized_bodies() {
    for chunked in [false, true] {
        let (received, server) = response(vec![b'x'; MAX_RESPONSE_BYTES + 1], chunked).await;
        assert_eq!(
            read_body(received).await.unwrap_err(),
            TrackerUnavailableReason::InvalidResponse
        );
        server.join().unwrap();
    }
}

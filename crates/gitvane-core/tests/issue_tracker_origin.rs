use std::io::ErrorKind;
use std::net::TcpListener;
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use gitvane_core::issue_trackers::{connect_impl, TrackerService};
use shared_errors::Error;
use shared_types::TrackerConnection;

#[tokio::test]
async fn origin_change_rejects_without_verifying_the_new_origin() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let existing = TrackerConnection {
        connection_id: "work".to_string(),
        base_url: "https://tracker.example/".to_string(),
        label: "Work".to_string(),
    };
    store::put_tracker_connection(&store, &existing).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let (stop_sender, stop_receiver) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut accepted = 0;
        while stop_receiver.try_recv().is_err() {
            match listener.accept() {
                Ok((socket, _)) => {
                    accepted += 1;
                    drop(socket);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("listener failed: {error}"),
            }
        }
        accepted
    });
    let changed = TrackerConnection { base_url: format!("https://{address}/"), ..existing };
    let result = connect_impl(&TrackerService::new(store), changed, "secret".to_string()).await;
    stop_sender.send(()).unwrap();
    let accepted = server.join().unwrap();
    assert!(matches!(
        result,
        Err(Error::Validation { reason })
            if reason == "remove the connection before changing its base URL"
    ));
    assert_eq!(accepted, 0);
}

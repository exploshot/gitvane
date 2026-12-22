#[path = "support/raw_records.rs"]
mod raw_records;
use raw_records::write_blob;

use shared_errors::Error;
use store::engine::{APP_SETTINGS, RecordKey};
use store::{DURABLE_RECORD_ENCODING_VERSION, SavedWindowBounds, WindowMode, WindowRect};
use store::{get_window_bounds, open_app_sql_store, put_window_bounds};

const WINDOW_BOUNDS_KEY: &str = "window_bounds";

fn bounds(width: f32, mode: WindowMode) -> SavedWindowBounds {
    let rect = WindowRect { x: 10.0, y: 20.0, width, height: 600.0 };
    SavedWindowBounds { rect, mode, display_id: Some("display-uuid".to_owned()) }
}

#[test]
fn window_bounds_round_trip_and_zero_size_malformed_or_older_records_fail_by_operation() {
    let encode = |width| serde_json::to_vec(&bounds(width, WindowMode::Windowed)).unwrap();
    let current = DURABLE_RECORD_ENCODING_VERSION;
    for (version, body, expected) in [
        (current, encode(0.0), "window_bounds_validate"),
        (current, br#"{"rect":null}"#.to_vec(), "durable_decode"),
        (current - 1, encode(800.0), "durable_unknown_encoding"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let store = open_app_sql_store(directory.path()).unwrap();
        assert_eq!(get_window_bounds(&store).unwrap(), None);
        for saved in [bounds(800.0, WindowMode::Windowed), bounds(1200.0, WindowMode::Maximized)] {
            put_window_bounds(&store, &saved).unwrap();
            assert_eq!(get_window_bounds(&store).unwrap(), Some(saved));
        }
        write_blob(
            &store,
            &APP_SETTINGS,
            &RecordKey::new().text(WINDOW_BOUNDS_KEY),
            WINDOW_BOUNDS_KEY,
            &[vec![version], body].concat(),
        )
        .unwrap();
        let result = get_window_bounds(&store);
        assert!(matches!(result, Err(Error::Store { operation, .. }) if operation == expected));
    }
}

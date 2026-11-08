use shared_types::window_bounds::{SavedWindowBounds, WindowMode, WindowRect};
use store::{get_window_bounds, open_app_sql_store, put_window_bounds};

fn bounds(width: f32, mode: WindowMode) -> SavedWindowBounds {
    SavedWindowBounds {
        rect: WindowRect { x: 10.0, y: 20.0, width, height: 600.0 },
        mode,
        display_id: Some("display-uuid".to_owned()),
    }
}

#[test]
fn a_fresh_store_has_no_saved_window_bounds() {
    let directory = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(directory.path()).unwrap();
    assert_eq!(get_window_bounds(&store).unwrap(), None);
}

#[test]
fn saved_window_bounds_round_trip_and_replace() {
    let directory = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(directory.path()).unwrap();
    let first = bounds(800.0, WindowMode::Windowed);
    put_window_bounds(&store, &first).unwrap();
    assert_eq!(get_window_bounds(&store).unwrap(), Some(first));
    let second = bounds(1200.0, WindowMode::Maximized);
    put_window_bounds(&store, &second).unwrap();
    assert_eq!(get_window_bounds(&store).unwrap(), Some(second));
}

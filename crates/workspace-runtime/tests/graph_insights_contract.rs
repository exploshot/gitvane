use shared_types::{
    GraphDateBin, GraphDateMap, GraphDateSelection, GraphHeatMetric, GraphHeatPoint, GraphHeatRange,
};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const SNAPSHOT: &str = "snapshot";

#[test]
fn graph_insight_requests_bound_heat_and_validate_date_brush() {
    let oversized = ReadOperation::GraphHeatRange {
        snapshot: SNAPSHOT.to_string(),
        start: 0,
        count: 257,
        metric: GraphHeatMetric::Churn,
    };
    assert!(oversized.validate_indexed_history().is_err());
    let reversed = ReadOperation::GraphDateSelection {
        snapshot: SNAPSHOT.to_string(),
        from_timestamp: 10,
        to_timestamp: 9,
    };
    assert!(reversed.validate_indexed_history().is_err());
    let valid = ReadOperation::GraphHeatRange {
        snapshot: SNAPSHOT.to_string(),
        start: 4,
        count: 2,
        metric: GraphHeatMetric::FilesChanged,
    };
    assert!(valid.validate_indexed_history().is_ok());
    let points =
        vec![GraphHeatPoint { position: 4, value: 3 }, GraphHeatPoint { position: 5, value: 1 }];
    assert_eq!(points.len(), 2);
    let response = ReadResult::GraphHeatRange(GraphHeatRange {
        snapshot: SNAPSHOT.to_string(),
        start: 4,
        metric: GraphHeatMetric::FilesChanged,
        points,
    });
    assert!(response.validate_indexed_history(&valid).is_ok());
    let stale = ReadOperation::GraphHeatRange {
        snapshot: "stale".to_string(),
        start: 4,
        count: 2,
        metric: GraphHeatMetric::FilesChanged,
    };
    assert!(response.validate_indexed_history(&stale).is_err());
}

#[test]
fn graph_date_responses_reject_misleading_counts_and_positions() {
    let request = ReadOperation::GraphDateMap { snapshot: SNAPSHOT.to_string() };
    let bins = vec![GraphDateBin { start_timestamp: 10, count: 1 }];
    assert_eq!(bins.len(), 1);
    let map = ReadResult::GraphDateMap(GraphDateMap {
        snapshot: SNAPSHOT.to_string(),
        indexed_count: 2,
        earliest_timestamp: 10,
        latest_timestamp: 10,
        bins,
    });
    assert!(map.validate_indexed_history(&request).is_err());
    let unordered_bins = vec![
        GraphDateBin { start_timestamp: 20, count: 1 },
        GraphDateBin { start_timestamp: 10, count: 1 },
    ];
    assert_eq!(unordered_bins.len(), 2);
    let unordered = ReadResult::GraphDateMap(GraphDateMap {
        snapshot: SNAPSHOT.to_string(),
        indexed_count: 2,
        earliest_timestamp: 10,
        latest_timestamp: 20,
        bins: unordered_bins,
    });
    assert!(unordered.validate_indexed_history(&request).is_err());
    let request = ReadOperation::GraphDateSelection {
        snapshot: SNAPSHOT.to_string(),
        from_timestamp: 10,
        to_timestamp: 20,
    };
    let selection = ReadResult::GraphDateSelection(GraphDateSelection {
        snapshot: SNAPSHOT.to_string(),
        indexed_count: 10,
        from_timestamp: 10,
        to_timestamp: 20,
        first_position: Some(8),
        last_position: Some(3),
    });
    assert!(selection.validate_indexed_history(&request).is_err());
}

#[test]
fn graph_date_response_rejects_a_floor_rounded_bin_start() {
    let request = ReadOperation::GraphDateMap { snapshot: SNAPSHOT.to_string() };
    let layout = store::GraphDateBins::new(0, 100).expect("date bins");
    assert!(layout.bin_count() > 1);
    let bins = (0..layout.bin_count())
        .map(|index| GraphDateBin {
            start_timestamp: if index == 1 {
                1
            } else {
                layout.bounds(index).expect("bin bounds").0
            },
            count: if index == 0 {
                2
            } else if index + 1 == layout.bin_count() {
                1
            } else {
                0
            },
        })
        .collect::<Vec<_>>();
    assert_eq!(bins.len(), layout.bin_count());
    let response = ReadResult::GraphDateMap(GraphDateMap {
        snapshot: SNAPSHOT.to_string(),
        indexed_count: 3,
        earliest_timestamp: 0,
        latest_timestamp: 100,
        bins,
    });
    assert!(response.validate_indexed_history(&request).is_err());
}

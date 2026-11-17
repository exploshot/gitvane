use gitvane_gpui::model::{BinRange, GraphInsights, bin_bounds};
use shared_types::repository_insights::{GraphDateBin, GraphDateMap};

fn date_map(earliest: i64, latest: i64, bins: usize) -> GraphDateMap {
    GraphDateMap {
        snapshot: "snapshot".to_owned(),
        indexed_count: bins as u64,
        earliest_timestamp: earliest,
        latest_timestamp: latest,
        bins: (0..bins).map(|_| GraphDateBin { start_timestamp: earliest, count: 1 }).collect(),
    }
}

#[test]
fn bins_tile_the_span_without_gaps_or_overlap() {
    let map = date_map(1000, 1009, 4);
    let mut previous_end = 999;
    for bin in 0..4 {
        let (start, end) = bin_bounds(&map, BinRange { from: bin, to: bin }).expect("bounds");
        assert_eq!(start, previous_end + 1);
        assert!(end >= start - 1);
        previous_end = end;
    }
    assert_eq!(previous_end, 1009);
}

#[test]
fn a_range_covers_its_first_and_last_bin() {
    let map = date_map(0, 63, 64);
    assert_eq!(bin_bounds(&map, BinRange { from: 2, to: 5 }).expect("bounds"), (2, 5));
}

#[test]
fn out_of_range_bins_are_refused() {
    let map = date_map(0, 9, 4);
    assert!(bin_bounds(&map, BinRange { from: 0, to: 4 }).is_err());
    assert!(bin_bounds(&map, BinRange { from: 3, to: 1 }).is_err());
    assert!(bin_bounds(&date_map(5, 1, 4), BinRange { from: 0, to: 0 }).is_err());
}

#[test]
fn two_clicks_make_an_ordered_range() {
    let mut insights = GraphInsights::default();
    assert_eq!(insights.click_bin(7), None);
    assert!(insights.marks(7));
    assert_eq!(insights.click_bin(3), Some(BinRange { from: 3, to: 7 }));
    assert!(insights.marks(5));
    assert!(!insights.marks(8));
    insights.clear();
    assert!(!insights.has_selection());
}

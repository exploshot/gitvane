use std::num::NonZeroU16;

use webview_wire::{
    AppToHelper, FRAME_MEMORY_BYTES, FRAME_SLOT_COUNT, MAX_FRAME_HEIGHT, MAX_FRAME_WIDTH,
    MAX_PAGE_SCALE, MAX_ROUTE_BYTES, MIN_PAGE_SCALE, PageRoute, PageSize, PageUnavailable,
    SCALE_UNIT, SlotId, decode, encode,
};

fn decoded(body: &str) -> shared_errors::Result<Option<AppToHelper>> {
    let mut pending = u32::try_from(body.len()).expect("fits u32").to_be_bytes().to_vec();
    pending.extend_from_slice(body.as_bytes());
    decode(&mut pending)
}

#[test]
fn a_route_that_could_name_another_address_or_split_a_line_is_refused() {
    let long = format!("/{}", "a".repeat(MAX_ROUTE_BYTES));
    let refused = ["", "index.html", "@example.org/", ":81/", "/a b", "/a\r\nb", "/\u{e4}", &long];
    for route in refused {
        assert!(PageRoute::try_from(route.to_owned()).is_err(), "{route:?}");
    }
    assert!(PageRoute::try_from("/a?b=c#d".to_owned()).is_ok());
}

#[test]
fn a_page_larger_than_one_frame_slot_is_refused_after_scaling() {
    assert!(PageSize::checked(MAX_FRAME_WIDTH, MAX_FRAME_HEIGHT, SCALE_UNIT).is_ok());
    let refused = [
        (0, 1, SCALE_UNIT),
        (1, 0, SCALE_UNIT),
        (MAX_FRAME_WIDTH, 1, SCALE_UNIT + 1),
        (1, MAX_FRAME_HEIGHT, SCALE_UNIT + 1),
        (1, 1, MIN_PAGE_SCALE - 1),
        (1, 1, MAX_PAGE_SCALE + 1),
        (u32::MAX, u32::MAX, MAX_PAGE_SCALE),
    ];
    for (width, height, scale) in refused {
        assert!(PageSize::checked(width, height, scale).is_err(), "{width} {height} {scale}");
    }
}

#[test]
fn an_open_message_is_checked_while_it_is_decoded() {
    let open = |port: &str, route: &str, scale: &str| {
        decoded(&format!(
            r#"{{"type":"open","port":{port},"route":"{route}","size":{{"width":9,"height":9,"scale":{scale}}}}}"#
        ))
    };
    assert!(open("4173", "/", "1000").expect("valid").is_some());
    assert!(open("0", "/", "1000").is_err());
    assert!(open("4173", "//a b", "1000").is_err());
    assert!(open("4173", "/", "0").is_err());
}

#[test]
fn an_open_message_round_trips_through_the_wire() {
    let sent = AppToHelper::Open {
        port: NonZeroU16::new(4173).expect("port"),
        route: PageRoute::try_from("/start".to_owned()).expect("route"),
        size: PageSize::checked(1100, 900, 1500).expect("size"),
        script: None,
    };
    let mut pending = encode(&sent).expect("encode open");
    assert_eq!(decode::<AppToHelper>(&mut pending).expect("decode open"), Some(sent));
}

#[test]
fn the_slots_fill_the_frame_memory_without_overlap() {
    let offsets: Vec<u64> = (0..FRAME_SLOT_COUNT)
        .map(|slot| SlotId::try_from(slot).expect("slot in range").offset())
        .collect();
    assert_eq!(offsets.len(), usize::from(FRAME_SLOT_COUNT));
    let slot_bytes = FRAME_MEMORY_BYTES / u64::from(FRAME_SLOT_COUNT);
    for (index, offset) in (0u64..).zip(offsets) {
        assert_eq!(offset, index * slot_bytes);
    }
}

#[test]
fn every_reason_for_no_page_is_an_error_with_its_own_code() {
    let reasons = [PageUnavailable::Sandbox, PageUnavailable::Policy, PageUnavailable::LeftPreview];
    let mut codes = Vec::new();
    for reason in reasons {
        let error = shared_errors::Error::from(reason);
        assert_eq!(PageUnavailable::reason_of(&error), Some(reason));
        codes.push(error.code());
    }
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), reasons.len());
}

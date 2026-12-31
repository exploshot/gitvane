use webview_wire::{
    FrameDescriptor, MAX_FRAME_HEIGHT, MAX_FRAME_SLOT_BYTES, MAX_FRAME_WIDTH, SlotId,
};

fn slot() -> SlotId {
    SlotId::try_from(0).expect("slot zero is valid")
}

#[test]
fn a_zero_dimension_is_refused() {
    assert!(FrameDescriptor::checked(slot(), 0, 900, 4 * 1100).is_err());
    assert!(FrameDescriptor::checked(slot(), 1100, 0, 4 * 1100).is_err());
}

#[test]
fn a_width_or_height_past_the_cap_is_refused() {
    assert!(
        FrameDescriptor::checked(slot(), MAX_FRAME_WIDTH + 1, 900, 4 * (MAX_FRAME_WIDTH + 1))
            .is_err()
    );
    assert!(FrameDescriptor::checked(slot(), 1100, MAX_FRAME_HEIGHT + 1, 4 * 1100).is_err());
}

#[test]
fn a_stride_narrower_than_one_row_is_refused() {
    let error = FrameDescriptor::checked(slot(), 1100, 900, 4 * 1100 - 1).expect_err("too narrow");
    assert_eq!(error.code(), "webview_wire_frame_stride_too_small");
}

#[test]
fn a_padded_stride_that_pushes_the_slot_past_its_budget_is_refused() {
    let row_bytes = 4 * MAX_FRAME_WIDTH;
    let padded_stride = row_bytes * 5;
    let error = FrameDescriptor::checked(slot(), MAX_FRAME_WIDTH, MAX_FRAME_HEIGHT, padded_stride)
        .expect_err("exceeds the slot budget");
    assert_eq!(error.code(), "webview_wire_frame_size_overflow");
}

#[test]
fn the_largest_allowed_frame_fits_in_one_slot() {
    let row_bytes = 4 * MAX_FRAME_WIDTH;
    let descriptor = FrameDescriptor::checked(slot(), MAX_FRAME_WIDTH, MAX_FRAME_HEIGHT, row_bytes)
        .expect("the documented maximum stays inside the slot budget");
    assert!(descriptor.byte_len() <= MAX_FRAME_SLOT_BYTES);
}

#[test]
fn a_typical_preview_frame_reports_the_expected_byte_length() {
    let descriptor = FrameDescriptor::checked(slot(), 1100, 900, 4 * 1100).expect("valid frame");
    assert_eq!(descriptor.byte_len(), 1100 * 4 * 900);
}

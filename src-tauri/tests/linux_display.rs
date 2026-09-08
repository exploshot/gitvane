#![cfg(target_os = "linux")]

use ngg::linux_display::{corrected_xft_dpi, DEFAULT_FONT_DPI, GTK_DPI_UNITS};

#[test]
fn unknown_and_zero_dpi_receive_positive_logical_resolution() {
    let expected = Some(DEFAULT_FONT_DPI * GTK_DPI_UNITS);
    assert_eq!(corrected_xft_dpi(-1), expected);
    assert_eq!(corrected_xft_dpi(0), expected);
    assert_eq!(corrected_xft_dpi(i32::MIN), expected);
    assert!(DEFAULT_FONT_DPI > 0);
}

#[test]
fn configured_font_dpi_is_preserved_including_fractional_scaling() {
    assert_eq!(corrected_xft_dpi(72 * GTK_DPI_UNITS), None);
    assert_eq!(corrected_xft_dpi(96 * GTK_DPI_UNITS), None);
    assert_eq!(corrected_xft_dpi(120 * GTK_DPI_UNITS), None);
    assert_eq!(corrected_xft_dpi(144 * GTK_DPI_UNITS), None);
    assert_eq!(corrected_xft_dpi(192 * GTK_DPI_UNITS), None);
}

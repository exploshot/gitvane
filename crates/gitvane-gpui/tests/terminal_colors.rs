use gitvane_gpui::model::{terminal_color_rgb, terminal_palette_colors};
use gitvane_gpui::theme::palette_of;
use gitvane_terminal::TerminalColor;

const READABLE_ANSI_INDICES: [usize; 7] = [1, 2, 3, 4, 5, 6, 7];
const MINIMUM_READABLE_CONTRAST: f64 = 4.5;

fn srgb_channel(value: u8) -> f64 {
    let channel = f64::from(value) / 255.0;
    if channel <= 0.03928 { channel / 12.92 } else { ((channel + 0.055) / 1.055).powf(2.4) }
}

fn relative_luminance((r, g, b): (u8, u8, u8)) -> f64 {
    0.2126 * srgb_channel(r) + 0.7152 * srgb_channel(g) + 0.0722 * srgb_channel(b)
}

fn contrast_ratio(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let (lum_a, lum_b) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if lum_a > lum_b { (lum_a, lum_b) } else { (lum_b, lum_a) };
    (hi + 0.05) / (lo + 0.05)
}

#[test]
fn readable_ansi_colors_contrast_with_the_background_in_both_themes() {
    for dark in [true, false] {
        let palette = palette_of(dark);
        let colors = terminal_palette_colors(&palette);
        for index in READABLE_ANSI_INDICES {
            let ratio = contrast_ratio(colors.ansi[index], colors.background);
            assert!(
                ratio >= MINIMUM_READABLE_CONTRAST,
                "dark={dark} ansi[{index}]={:?} background={:?} ratio={ratio}",
                colors.ansi[index],
                colors.background,
            );
        }
    }
}

#[test]
fn foreground_and_background_are_distinct_in_both_themes() {
    for dark in [true, false] {
        let colors = terminal_palette_colors(&palette_of(dark));
        assert_ne!(colors.foreground, colors.background);
        assert!(contrast_ratio(colors.foreground, colors.background) >= MINIMUM_READABLE_CONTRAST);
    }
}

#[test]
fn indexed_color_cube_resolves_the_standard_xterm_red() {
    let palette = palette_of(true);
    assert_eq!(terminal_color_rgb(&palette, TerminalColor::Indexed(196)), (255, 0, 0));
}

#[test]
fn indexed_color_grayscale_ramp_spans_near_black_to_near_white() {
    let palette = palette_of(true);
    assert_eq!(terminal_color_rgb(&palette, TerminalColor::Indexed(232)), (8, 8, 8));
    assert_eq!(terminal_color_rgb(&palette, TerminalColor::Indexed(255)), (238, 238, 238));
}

#[test]
fn truecolor_passes_through_unchanged() {
    let palette = palette_of(false);
    assert_eq!(terminal_color_rgb(&palette, TerminalColor::Rgb(12, 34, 56)), (12, 34, 56));
}

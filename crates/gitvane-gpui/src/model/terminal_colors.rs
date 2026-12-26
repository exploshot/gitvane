use gitvane_terminal::TerminalColor;
use gpui::{Hsla, rgb};

use crate::theme::Palette;

const CUBE_SIDE: u8 = 6;
const CUBE_START: u8 = 16;
const CUBE_END: u8 = 231;
const CUBE_STOPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
const GRAYSCALE_START: u8 = 232;
const GRAYSCALE_BASE: u16 = 8;
const GRAYSCALE_STEP: u16 = 10;

const NAMED_FOREGROUND: u16 = 256;
const NAMED_BACKGROUND: u16 = 257;
const NAMED_CURSOR: u16 = 258;
const NAMED_DIM_BLACK: u16 = 259;
const NAMED_DIM_WHITE: u16 = 266;
const NAMED_BRIGHT_FOREGROUND: u16 = 267;
const NAMED_DIM_FOREGROUND: u16 = 268;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalPaletteColors {
    pub foreground: (u8, u8, u8),
    pub background: (u8, u8, u8),
    pub cursor: (u8, u8, u8),
    pub ansi: [(u8, u8, u8); 16],
}

fn split_channels(packed: u32) -> (u8, u8, u8) {
    (((packed >> 16) & 0xFF) as u8, ((packed >> 8) & 0xFF) as u8, (packed & 0xFF) as u8)
}

fn base_sixteen(palette: &Palette, index: u16) -> u32 {
    match index {
        0 => {
            if palette.is_dark {
                palette.surface_sunken
            } else {
                palette.text
            }
        }
        1 | 9 => palette.ansi_red,
        2 | 10 => palette.ansi_green,
        3 | 11 => palette.ansi_yellow,
        4 | 12 => palette.ansi_blue,
        5 | 13 => palette.ansi_magenta,
        6 | 14 => palette.ansi_cyan,
        7 => palette.ansi_white,
        8 => palette.ansi_dim,
        _ => palette.text,
    }
}

fn named_color(palette: &Palette, index: u16) -> u32 {
    match index {
        0..=15 => base_sixteen(palette, index),
        NAMED_FOREGROUND | NAMED_BRIGHT_FOREGROUND => palette.text,
        NAMED_BACKGROUND => palette.diff_surface,
        NAMED_CURSOR => palette.accent,
        NAMED_DIM_FOREGROUND => palette.text_faint,
        NAMED_DIM_BLACK..=NAMED_DIM_WHITE => base_sixteen(palette, index - NAMED_DIM_BLACK),
        _ => palette.text,
    }
}

fn cube_component(step: u8) -> u8 {
    CUBE_STOPS[usize::from(step.min(CUBE_SIDE - 1))]
}

fn indexed_color(palette: &Palette, index: u8) -> (u8, u8, u8) {
    match index {
        0..=15 => split_channels(named_color(palette, u16::from(index))),
        CUBE_START..=CUBE_END => {
            let offset = index - CUBE_START;
            let blue = offset % CUBE_SIDE;
            let green = (offset / CUBE_SIDE) % CUBE_SIDE;
            let red = offset / (CUBE_SIDE * CUBE_SIDE);
            (cube_component(red), cube_component(green), cube_component(blue))
        }
        _ => {
            let level = GRAYSCALE_BASE + GRAYSCALE_STEP * u16::from(index - GRAYSCALE_START);
            let level = level.min(u16::from(u8::MAX)) as u8;
            (level, level, level)
        }
    }
}

pub fn terminal_color_rgb(palette: &Palette, color: TerminalColor) -> (u8, u8, u8) {
    match color {
        TerminalColor::Named(index) => split_channels(named_color(palette, index)),
        TerminalColor::Indexed(index) => indexed_color(palette, index),
        TerminalColor::Rgb(r, g, b) => (r, g, b),
    }
}

pub fn terminal_color_hsla(palette: &Palette, color: TerminalColor) -> Hsla {
    let (r, g, b) = terminal_color_rgb(palette, color);
    Hsla::from(rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)))
}

pub fn terminal_palette_colors(palette: &Palette) -> TerminalPaletteColors {
    let mut ansi = [(0_u8, 0_u8, 0_u8); 16];
    for (index, slot) in ansi.iter_mut().enumerate() {
        *slot = split_channels(base_sixteen(palette, index as u16));
    }
    TerminalPaletteColors {
        foreground: split_channels(palette.text),
        background: split_channels(palette.diff_surface),
        cursor: split_channels(palette.accent),
        ansi,
    }
}

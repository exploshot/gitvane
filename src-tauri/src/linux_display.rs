use gtk::prelude::*;

pub const DEFAULT_FONT_DPI: i32 = 96;
pub const GTK_DPI_UNITS: i32 = 1024;

pub fn corrected_xft_dpi(current: i32) -> Option<i32> {
    if current > 0 {
        None
    } else {
        Some(DEFAULT_FONT_DPI * GTK_DPI_UNITS)
    }
}

pub fn initialize() -> shared_errors::Result<()> {
    gtk::init().map_err(|error| shared_errors::Error::Ipc {
        detail: format!("Linux display initialization failed: {error}"),
    })?;
    let settings = gtk::Settings::default().ok_or_else(|| shared_errors::Error::Ipc {
        detail: "Linux display settings are unavailable".to_string(),
    })?;
    if let Some(dpi) = corrected_xft_dpi(settings.gtk_xft_dpi()) {
        eprintln!("Linux display: replacing unknown font DPI with {DEFAULT_FONT_DPI}");
        settings.set_gtk_xft_dpi(dpi);
    }
    Ok(())
}

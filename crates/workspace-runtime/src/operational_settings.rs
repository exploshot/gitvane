use shared_errors::{Error, Result};
use shared_types::AppSettings;
use shared_types::durable::{MAX_UI_FONT_SIZE_PX, MIN_UI_FONT_SIZE_PX};

fn validate_appearance(settings: &AppSettings) -> Result<()> {
    if !(MIN_UI_FONT_SIZE_PX..=MAX_UI_FONT_SIZE_PX).contains(&settings.appearance.font_size_px) {
        return Err(Error::Validation {
            reason: format!(
                "UI font size must be between {MIN_UI_FONT_SIZE_PX} and {MAX_UI_FONT_SIZE_PX} px"
            ),
        });
    }
    Ok(())
}

pub fn app_settings(store: &store::SqlStore) -> Result<AppSettings> {
    match store::get_app_settings(store)? {
        Some(settings) => {
            validate_appearance(&settings)?;
            Ok(settings)
        }
        None => Ok(AppSettings::default()),
    }
}

pub fn save_app_settings(store: &store::SqlStore, settings: &AppSettings) -> Result<()> {
    validate_appearance(settings)?;
    settings.review_order.validated()?;
    settings.dependency_insights.validated()?;
    store::put_app_settings(store, settings)
}

use shared_errors::Result;
use shared_types::AppSettings;

pub fn app_settings(store: &store::SqlStore) -> Result<AppSettings> {
    match store::get_app_settings(store)? {
        Some(settings) => Ok(settings),
        None => Ok(AppSettings::default()),
    }
}

pub fn save_app_settings(store: &store::SqlStore, settings: &AppSettings) -> Result<()> {
    settings.review_order.validated()?;
    settings.dependency_insights.validated()?;
    store::put_app_settings(store, settings)
}

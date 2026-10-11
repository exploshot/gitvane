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
    validate_worktrees(&settings.worktrees)?;
    settings.review_order.validated()?;
    settings.dependency_insights.validated()?;
    store::put_app_settings(store, settings)
}

fn validate_worktrees(settings: &shared_types::WorktreeSettings) -> Result<()> {
    let template = &settings.default_parent_template;
    if template.chars().any(char::is_control)
        || !template.is_empty() && !std::path::Path::new(template).is_absolute()
        || template.contains('{')
            && !template
                .replace("{repo}", "")
                .replace("{branch}", "")
                .chars()
                .all(|ch| ch != '{' && ch != '}')
        || settings.branch_prefix.chars().any(char::is_control)
        || settings.branch_prefix.starts_with('/')
        || settings.branch_prefix.contains("..")
    {
        return Err(Error::Validation { reason: "invalid worktree settings".to_owned() });
    }
    Ok(())
}

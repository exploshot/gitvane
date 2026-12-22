use shared_errors::SettingsEditRejection;
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingKind, SettingScope};
use shared_types::{AppSettings, RepositorySettings};
use workspace_runtime::settings_document::{NumberBounds, SettingDisplay, SettingsDocument};
use workspace_runtime::settings_watch::{EffectiveSettings, Sourced};

const NOT_A_NUMBER: &str = "plenty";

fn document() -> SettingsDocument {
    let effective = EffectiveSettings {
        app: AppSettings::default(),
        structural_merge: Sourced { value: true, source: SettingScope::Global },
        os_sandbox_agents: Sourced { value: true, source: SettingScope::Global },
    };
    let common = std::path::Path::new("repository.git");
    let repository = RepositorySettings::default();
    SettingsDocument::new(&effective, Some((common, &repository))).expect("document")
}

fn number_rows(document: &SettingsDocument) -> Vec<(&'static str, u64, NumberBounds)> {
    document
        .rows(SettingScope::Global)
        .filter_map(|row| match row.display {
            SettingDisplay::Number { value, bounds } => {
                Some((row.descriptor.id.key(), value, bounds))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn every_numeric_row_accepts_its_bounds_and_rejects_just_outside() {
    let document = document();
    let rows = number_rows(&document);
    let descriptors = SETTING_DESCRIPTORS
        .iter()
        .filter(|descriptor| matches!(descriptor.kind, SettingKind::Number { .. }))
        .count();
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), descriptors);
    for (key, _, bounds) in rows {
        let (min, max) = (bounds.unit.format(bounds.min), bounds.unit.format(bounds.max));
        assert_eq!(bounds.parse(&min), Ok(bounds.min), "{key}");
        assert_eq!(bounds.parse(&max), Ok(bounds.max), "{key}");
        let below = bounds.unit.format(bounds.min - 1);
        let above = bounds.unit.format(bounds.max + 1);
        assert_eq!(bounds.parse(&below), Err(SettingsEditRejection::NumberOutOfRange), "{key}");
        assert_eq!(bounds.parse(&above), Err(SettingsEditRejection::NumberOutOfRange), "{key}");
    }
}

#[test]
fn an_unparsable_value_is_a_typed_rejection_not_a_clamp() {
    let document = document();
    let rows = number_rows(&document);
    assert!(!rows.is_empty());
    for (key, _, bounds) in rows {
        assert_eq!(
            bounds.parse(NOT_A_NUMBER),
            Err(SettingsEditRejection::NumberNotParsable),
            "{key}"
        );
        assert_eq!(bounds.parse(""), Err(SettingsEditRejection::NumberNotParsable), "{key}");
    }
}

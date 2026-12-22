use crate::copy;
use crate::model::ManagedCommand;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerAction {
    CycleSource,
    Edit(LayerField, String),
    Build,
    Refresh,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LayerField {
        Name => (copy::LAYER_NAME, copy::LAYER_NAME_PLACEHOLDER, None),
        Packages => (
            copy::LAYER_PACKAGES,
            copy::LAYER_PACKAGES_PLACEHOLDER,
            Some(copy::LAYER_PACKAGES_HINT),
        ),
        Flake => (
            copy::LAYER_FLAKE,
            copy::LAYER_FLAKE_PLACEHOLDER,
            Some(copy::LAYER_FLAKE_HINT),
        ),
    }
    label: &'static str = 0;
    placeholder: &'static str = 1;
    hint: Option<&'static str> = 2;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum LayerSource {
    #[default]
    Packages,
    Flake,
}

#[derive(Debug, Default)]
pub struct LayerForm {
    source: LayerSource,
    name: String,
    packages: String,
    flake: String,
}

impl LayerForm {
    pub fn fields(&self) -> [LayerField; 2] {
        match self.source {
            LayerSource::Packages => [LayerField::Name, LayerField::Packages],
            LayerSource::Flake => [LayerField::Name, LayerField::Flake],
        }
    }

    pub fn source_label(&self) -> &'static str {
        match self.source {
            LayerSource::Packages => copy::LAYER_SOURCE_PACKAGES,
            LayerSource::Flake => copy::LAYER_SOURCE_FLAKE,
        }
    }

    pub fn cycle_source(&mut self) {
        self.source = match self.source {
            LayerSource::Packages => LayerSource::Flake,
            LayerSource::Flake => LayerSource::Packages,
        };
    }

    pub fn text(&self, field: LayerField) -> &str {
        match field {
            LayerField::Name => &self.name,
            LayerField::Packages => &self.packages,
            LayerField::Flake => &self.flake,
        }
    }

    pub fn set_text(&mut self, field: LayerField, text: String) {
        match field {
            LayerField::Name => self.name = text,
            LayerField::Packages => self.packages = text,
            LayerField::Flake => self.flake = text,
        }
    }

    pub fn clear(&mut self) {
        self.name.clear();
        self.packages.clear();
        self.flake.clear();
    }

    pub fn command(&self) -> ManagedCommand {
        let (packages, flake_ref) = match self.source {
            LayerSource::Packages => {
                (self.packages.split_whitespace().map(str::to_owned).collect(), None)
            }
            LayerSource::Flake => (Vec::new(), Some(self.flake.trim().to_owned())),
        };
        ManagedCommand::BuildLayer { name: self.name.trim().to_owned(), packages, flake_ref }
    }
}

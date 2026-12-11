use crate::copy;
use crate::model::ManagedCommand;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerAction {
    CycleSource,
    Edit(LayerField, String),
    Build,
    Refresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerField {
    Name,
    Packages,
    Flake,
}

impl LayerField {
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => copy::LAYER_NAME,
            Self::Packages => copy::LAYER_PACKAGES,
            Self::Flake => copy::LAYER_FLAKE,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Name => copy::LAYER_NAME_PLACEHOLDER,
            Self::Packages => copy::LAYER_PACKAGES_PLACEHOLDER,
            Self::Flake => copy::LAYER_FLAKE_PLACEHOLDER,
        }
    }

    pub fn hint(self) -> Option<&'static str> {
        match self {
            Self::Name => None,
            Self::Packages => Some(copy::LAYER_PACKAGES_HINT),
            Self::Flake => Some(copy::LAYER_FLAKE_HINT),
        }
    }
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

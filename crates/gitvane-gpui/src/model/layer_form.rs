use crate::copy;
use crate::model::ManagedCommand;
use crate::symbols;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerAction {
    Open,
    Cancel,
    SetSourceMenu(bool),
    PickSource(LayerSource),
    Edit(LayerField, String),
    Build,
    Refresh,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LayerField {
        Name => (copy::LAYER_NAME.as_str(), symbols::LAYER_NAME_PLACEHOLDER),
        Packages => (
            copy::LAYER_PACKAGES.as_str(),
            copy::LAYER_PACKAGES_PLACEHOLDER.as_str(),
        ),
        Flake => (
            copy::LAYER_FLAKE.as_str(),
            copy::LAYER_FLAKE_PLACEHOLDER.as_str(),
        ),
    }
    label: &'static str = 0;
    placeholder: &'static str = 1;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LayerSource {
    #[default]
    Packages,
    Flake,
}

impl LayerSource {
    pub const ALL: [Self; 2] = [Self::Packages, Self::Flake];

    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Packages => copy::LAYER_SOURCE_PACKAGES,
            Self::Flake => copy::LAYER_SOURCE_FLAKE,
        }
    }
}

#[derive(Debug, Default)]
pub struct LayerForm {
    shown: bool,
    source: LayerSource,
    pub source_menu: bool,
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
        self.source.label().as_str()
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn open(&mut self) {
        self.shown = true;
    }

    pub fn close(&mut self) {
        self.shown = false;
        self.source_menu = false;
    }

    pub fn pick_source(&mut self, source: LayerSource) {
        self.source_menu = false;
        self.source = source;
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

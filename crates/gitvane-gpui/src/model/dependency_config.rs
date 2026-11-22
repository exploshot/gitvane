use gitvane_core::dependency_config::{ConfigFile, ConfigPreview, ConfigSection, ConfigTool};

use crate::copy;

#[derive(Debug, Default)]
pub struct DependencyConfigDialog {
    preview: Option<ConfigPreview>,
    tab: usize,
    writing: bool,
}

pub fn config_tool_label(tool: ConfigTool) -> &'static str {
    match tool {
        ConfigTool::Cargo => copy::DEPENDENCY_CONFIG_TOOL_CARGO,
        ConfigTool::Pnpm => copy::DEPENDENCY_CONFIG_TOOL_PNPM,
        ConfigTool::Npm => copy::DEPENDENCY_CONFIG_TOOL_NPM,
        ConfigTool::Yarn => copy::DEPENDENCY_CONFIG_TOOL_YARN,
        ConfigTool::Dependabot => copy::DEPENDENCY_CONFIG_TOOL_DEPENDABOT,
        ConfigTool::Waivers => copy::DEPENDENCY_CONFIG_TOOL_WAIVERS,
    }
}

impl DependencyConfigDialog {
    pub fn load(&mut self, preview: ConfigPreview) {
        self.preview = Some(preview);
    }

    pub fn pick(&mut self, tab: usize) {
        self.tab = tab;
    }

    pub fn loaded(&self) -> bool {
        self.preview.is_some()
    }

    pub fn sections(&self) -> &[ConfigSection] {
        self.preview.as_ref().map_or(&[], |preview| &preview.sections)
    }

    pub fn tab(&self) -> usize {
        self.tab
    }

    pub fn replaces(&self, path: &str) -> bool {
        self.preview.as_ref().is_some_and(|preview| preview.existing.iter().any(|p| p == path))
    }

    pub fn files(&self) -> Vec<ConfigFile> {
        self.sections().iter().flat_map(|section| section.files.iter().cloned()).collect()
    }

    pub fn writing(&self) -> bool {
        self.writing
    }

    pub fn begin_write(&mut self) -> bool {
        let ready = self.loaded() && !self.writing;
        self.writing |= ready;
        ready
    }

    pub fn end_write(&mut self) {
        self.writing = false;
    }
}

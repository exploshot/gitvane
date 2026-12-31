use gitvane_core::dependency_config::{ConfigNote, ConfigPreview, ConfigSection, ConfigTool};
use shared_types::ProjectFileWrite;

use crate::copy;

#[derive(Debug, Default)]
pub struct DependencyConfigDialog {
    preview: Option<ConfigPreview>,
    tab: usize,
    writing: bool,
}

pub fn config_tool_label(tool: ConfigTool) -> ::texts::Text {
    match tool {
        ConfigTool::Cargo => copy::DEPENDENCY_CONFIG_TOOL_CARGO,
        ConfigTool::Pnpm => copy::DEPENDENCY_CONFIG_TOOL_PNPM,
        ConfigTool::Npm => copy::DEPENDENCY_CONFIG_TOOL_NPM,
        ConfigTool::Yarn => copy::DEPENDENCY_CONFIG_TOOL_YARN,
        ConfigTool::Dependabot => copy::DEPENDENCY_CONFIG_TOOL_DEPENDABOT,
        ConfigTool::Waivers => copy::DEPENDENCY_CONFIG_TOOL_WAIVERS,
    }
}

pub fn config_tool_version(tool: ConfigTool) -> ::texts::Text {
    match tool {
        ConfigTool::Cargo => copy::DEPENDENCY_CONFIG_VERSION_CARGO,
        ConfigTool::Pnpm => copy::DEPENDENCY_CONFIG_VERSION_PNPM,
        ConfigTool::Npm => copy::DEPENDENCY_CONFIG_VERSION_NPM,
        ConfigTool::Yarn => copy::DEPENDENCY_CONFIG_VERSION_YARN,
        ConfigTool::Dependabot => copy::DEPENDENCY_CONFIG_VERSION_DEPENDABOT,
        ConfigTool::Waivers => copy::DEPENDENCY_CONFIG_VERSION_WAIVERS,
    }
}

pub fn config_note_copy(note: ConfigNote) -> ::texts::Text {
    match note {
        ConfigNote::NoPerPackageDefer => copy::DEPENDENCY_CONFIG_NOTE_NO_PER_PACKAGE_DEFER,
        ConfigNote::DeferStaysInStore => copy::DEPENDENCY_CONFIG_NOTE_DEFER_STAYS_IN_STORE,
        ConfigNote::ExpiryHeldByGitVane => copy::DEPENDENCY_CONFIG_NOTE_EXPIRY_HELD,
        ConfigNote::UnverifiedSyntax => copy::DEPENDENCY_CONFIG_NOTE_UNVERIFIED_SYNTAX,
        ConfigNote::AcceptedRiskLeftOut => copy::DEPENDENCY_CONFIG_ACCEPTED_RISK,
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
        self.sections()
            .iter()
            .flat_map(|section| &section.files)
            .any(|file| file.path == path && file.preimage.is_some())
    }

    pub fn has_files(&self) -> bool {
        self.sections().get(self.tab).is_some_and(|section| !section.files.is_empty())
    }

    pub fn files(&self) -> Vec<ProjectFileWrite> {
        self.sections().get(self.tab).map_or_else(Vec::new, |section| {
            section
                .files
                .iter()
                .map(|file| ProjectFileWrite {
                    path: file.path.clone(),
                    content: file.content.clone(),
                    preimage: file.preimage.clone(),
                })
                .collect()
        })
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

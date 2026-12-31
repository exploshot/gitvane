use std::collections::BTreeMap;

use shared_types::preview::PreviewIdentity;
use shared_types::preview_services::PreviewPlanValue;
use workspace_runtime::preview_setup::PreviewSetup;

use super::pull_request_preview::PreviewModel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewSetupMenu {
    Compose,
    Image(usize),
    StartScript,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewSetupAction {
    Open,
    Menu(Option<PreviewSetupMenu>),
    ChooseCompose(String),
    ChooseDockerfile(String, String),
    ChooseStartScript(String),
    TypeValue(String, PreviewPlanValue),
    CreateValues,
    TakeFile,
    Save,
    Close,
}

#[derive(Debug, Clone)]
pub struct PreviewSetupForm {
    pub identity: PreviewIdentity,
    pub view: Option<PreviewSetup>,
    pub menu: Option<PreviewSetupMenu>,
    pub typed: BTreeMap<String, PreviewPlanValue>,
    pub changed: bool,
    pub close_when_saved: bool,
}

impl PreviewModel {
    pub fn setup(&self) -> Option<&PreviewSetupForm> {
        self.setup.as_ref()
    }

    pub fn begin_setup(&mut self) -> Option<PreviewIdentity> {
        let identity = self.configurable_identity()?;
        self.setup = Some(PreviewSetupForm {
            identity: identity.clone(),
            view: None,
            menu: None,
            typed: BTreeMap::new(),
            changed: false,
            close_when_saved: false,
        });
        self.busy = true;
        Some(identity)
    }

    pub fn open_setup_menu(&mut self, menu: Option<PreviewSetupMenu>) {
        if let Some(setup) = &mut self.setup {
            setup.menu = menu;
        }
    }

    pub fn type_setup_value(&mut self, name: String, value: PreviewPlanValue) {
        if let Some(setup) = &mut self.setup {
            setup.typed.insert(name, value);
        }
    }

    pub fn begin_setup_change(&mut self, close: bool) -> Option<PreviewIdentity> {
        let busy = self.busy;
        let setup = self.setup.as_mut().filter(|_| !busy)?;
        setup.menu = None;
        setup.changed = true;
        setup.close_when_saved = close;
        self.busy = true;
        Some(setup.identity.clone())
    }

    pub fn apply_setup(&mut self, sequence: u64, view: PreviewSetup) {
        if !self.is_current(sequence) {
            return;
        }
        self.busy = false;
        if let Some(setup) = &mut self.setup {
            setup.view = Some(view);
        }
    }

    pub fn close_setup(&mut self) -> bool {
        self.setup.take().is_some_and(|setup| setup.changed)
    }
}

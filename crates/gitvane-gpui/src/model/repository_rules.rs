use workspace_runtime::repository_instructions::{
    InstructionsChange, RepositoryInstructions, RepositorySkill, SwitchState,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleEditor {
    pub id: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesAction {
    Add,
    Edit(String),
    Type(String),
    Save,
    Dismiss,
    SwitchRule(String, bool),
    RemoveRule(String),
    View(String),
    SwitchSkill(String, bool),
}

#[derive(Debug, Default)]
pub struct RepositoryRulesModel {
    instructions: Option<RepositoryInstructions>,
    editor: Option<RuleEditor>,
    viewing: Option<String>,
    saving: bool,
}

impl RepositoryRulesModel {
    pub fn instructions(&self) -> Option<&RepositoryInstructions> {
        self.instructions.as_ref()
    }

    pub fn editor(&self) -> Option<&RuleEditor> {
        self.editor.as_ref()
    }

    pub fn viewed(&self) -> Option<&RepositorySkill> {
        let id = self.viewing.as_ref()?;
        self.instructions.as_ref()?.skills.iter().find(|skill| &skill.id == id)
    }

    pub fn load(&mut self, instructions: RepositoryInstructions) {
        self.instructions = Some(instructions);
    }

    pub fn finish(&mut self, saved: Option<RepositoryInstructions>) {
        self.saving = false;
        if let Some(instructions) = saved {
            self.editor = None;
            self.viewing = None;
            self.load(instructions);
        }
    }

    pub fn act(&mut self, action: RulesAction) -> Option<InstructionsChange> {
        let change = match action {
            RulesAction::Add => {
                self.editor = Some(RuleEditor { id: None, text: String::new() });
                None
            }
            RulesAction::Edit(id) => {
                let rules = &self.instructions.as_ref()?.rules;
                let text = rules.iter().find(|rule| rule.id == id)?.value.clone();
                self.editor = Some(RuleEditor { id: Some(id), text });
                None
            }
            RulesAction::Type(text) => {
                self.editor.as_mut()?.text = text;
                None
            }
            RulesAction::Dismiss => {
                self.editor = None;
                self.viewing = None;
                None
            }
            RulesAction::View(id) => {
                self.viewing = Some(id);
                None
            }
            RulesAction::Save => {
                let editor =
                    self.editor.as_ref().filter(|editor| !editor.text.trim().is_empty())?;
                let value = editor.text.clone();
                Some(match editor.id.clone() {
                    Some(id) => {
                        InstructionsChange::SetRule { id, value: Some(value), enabled: None }
                    }
                    None => InstructionsChange::AddRule { id: None, value },
                })
            }
            RulesAction::SwitchRule(id, on) => {
                Some(InstructionsChange::SetRule { id, value: None, enabled: Some(on) })
            }
            RulesAction::RemoveRule(id) => Some(InstructionsChange::RemoveRule { id }),
            RulesAction::SwitchSkill(id, on) => {
                let skills = &self.instructions.as_ref()?.skills;
                let skill = skills.iter().find(|skill| skill.id == id)?;
                let shown_digest = match (on, skill.state) {
                    (true, SwitchState::Missing | SwitchState::Refused) => return None,
                    (true, _) => Some(skill.digest.clone()?),
                    (false, _) => None,
                };
                Some(InstructionsChange::SwitchSkill { id, shown_digest })
            }
        };
        if change.is_some() {
            if self.saving {
                return None;
            }
            self.saving = true;
        }
        change
    }
}

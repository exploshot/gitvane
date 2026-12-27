use workspace_runtime::repository_instructions::{
    InstructionsChange, RepositoryInstructions, RepositorySkill, SwitchState,
};
use workspace_runtime::repository_servers::{RepositoryServer, ServerLaunch};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleEditor {
    pub id: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerEditor {
    pub existing: bool,
    pub name: String,
    pub target: String,
    pub arguments: String,
    pub variables: String,
}

impl ServerEditor {
    fn launch(&self) -> ServerLaunch {
        let arguments = self.arguments.lines().filter(|line| !line.is_empty());
        ServerLaunch {
            target: self.target.trim().to_owned(),
            arguments: arguments.map(str::to_owned).collect(),
            variables: self.variables.split_whitespace().map(str::to_owned).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerField {
    Name,
    Target,
    Arguments,
    Variables,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    Rule(String),
    Server(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Viewed {
    Skill(String),
    Server(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesAction {
    Add,
    Edit(String),
    Type(String),
    Save,
    Dismiss,
    SwitchRule(String, bool),
    View(String),
    SwitchSkill(String, bool),
    AddServer,
    EditServer(String),
    TypeServer(ServerField, String),
    SaveServer,
    ViewServer(String),
    SwitchServer(String, bool),
    Remove(Removal),
    ConfirmRemove,
}

#[derive(Debug, Default)]
pub struct RepositoryRulesModel {
    instructions: Option<RepositoryInstructions>,
    editor: Option<RuleEditor>,
    server_editor: Option<ServerEditor>,
    viewing: Option<Viewed>,
    removing: Option<Removal>,
    saving: bool,
}

impl RepositoryRulesModel {
    pub fn instructions(&self) -> Option<&RepositoryInstructions> {
        self.instructions.as_ref()
    }

    pub fn editor(&self) -> Option<&RuleEditor> {
        self.editor.as_ref()
    }

    pub fn server_editor(&self) -> Option<&ServerEditor> {
        self.server_editor.as_ref()
    }

    pub fn removing(&self) -> Option<&Removal> {
        self.removing.as_ref()
    }

    pub fn viewed_skill(&self) -> Option<&RepositorySkill> {
        let Some(Viewed::Skill(id)) = &self.viewing else { return None };
        self.instructions.as_ref()?.skills.iter().find(|skill| &skill.id == id)
    }

    pub fn viewed_server(&self) -> Option<&RepositoryServer> {
        let Some(Viewed::Server(name)) = &self.viewing else { return None };
        self.server(name)
    }

    fn server(&self, name: &str) -> Option<&RepositoryServer> {
        self.instructions.as_ref()?.servers.iter().find(|server| server.name == name)
    }

    pub fn load(&mut self, instructions: RepositoryInstructions) {
        self.instructions = Some(instructions);
    }

    fn close(&mut self) {
        self.editor = None;
        self.server_editor = None;
        self.viewing = None;
        self.removing = None;
    }

    pub fn finish(&mut self, saved: Option<RepositoryInstructions>) {
        self.saving = false;
        if let Some(instructions) = saved {
            self.close();
            self.load(instructions);
        }
    }

    pub fn act(&mut self, action: RulesAction) -> Option<InstructionsChange> {
        let change = self.change(action)?;
        if self.saving {
            return None;
        }
        self.saving = true;
        Some(change)
    }

    fn change(&mut self, action: RulesAction) -> Option<InstructionsChange> {
        match action {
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
            RulesAction::Dismiss => {
                self.close();
                None
            }
            RulesAction::SwitchRule(id, on) => {
                Some(InstructionsChange::SetRule { id, value: None, enabled: Some(on) })
            }
            RulesAction::View(id) => {
                self.viewing = Some(Viewed::Skill(id));
                None
            }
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
            RulesAction::AddServer => {
                self.server_editor = Some(ServerEditor::default());
                None
            }
            RulesAction::EditServer(name) => {
                let launch = self.server(&name)?.launch.as_ref()?;
                self.server_editor = Some(ServerEditor {
                    existing: true,
                    target: launch.target.clone(),
                    arguments: launch.arguments.join("\n"),
                    variables: launch.variables.join(" "),
                    name,
                });
                None
            }
            RulesAction::TypeServer(field, text) => {
                let editor = self.server_editor.as_mut()?;
                match field {
                    ServerField::Name => editor.name = text,
                    ServerField::Target => editor.target = text,
                    ServerField::Arguments => editor.arguments = text,
                    ServerField::Variables => editor.variables = text,
                }
                None
            }
            RulesAction::SaveServer => {
                let editor = self.server_editor.as_ref().filter(|editor| {
                    !editor.name.trim().is_empty() && !editor.target.trim().is_empty()
                })?;
                let (name, launch) = (editor.name.trim().to_owned(), editor.launch());
                Some(if editor.existing {
                    InstructionsChange::SetServer { name, launch }
                } else {
                    InstructionsChange::AddServer { name, launch }
                })
            }
            RulesAction::ViewServer(name) => {
                self.viewing = Some(Viewed::Server(name));
                None
            }
            RulesAction::SwitchServer(name, on) => {
                let shown_digest =
                    if on { Some(self.server(&name)?.digest.clone()?) } else { None };
                Some(InstructionsChange::SwitchServer { name, shown_digest })
            }
            RulesAction::Remove(removal) => {
                self.removing = Some(removal);
                None
            }
            RulesAction::ConfirmRemove => Some(match self.removing.clone()? {
                Removal::Rule(id) => InstructionsChange::RemoveRule { id },
                Removal::Server(name) => InstructionsChange::RemoveServer { name },
            }),
        }
    }
}

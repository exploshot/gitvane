use shared_types::{CommitIdentity, IdentityValues};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityScope {
    Everywhere,
    Repository,
    Commit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityAction {
    Name(String),
    Email(String),
    Scope(IdentityScope),
    Cancel,
    Save,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityForm {
    pub name: String,
    pub email: String,
    pub scope: IdentityScope,
    pub scopes: &'static [IdentityScope],
    pub addresses: Vec<String>,
}

impl IdentityForm {
    pub fn new(current: IdentityValues, in_repository: bool, addresses: Vec<String>) -> Self {
        let scopes: &'static [IdentityScope] = if in_repository {
            &[IdentityScope::Everywhere, IdentityScope::Repository, IdentityScope::Commit]
        } else {
            &[IdentityScope::Everywhere]
        };
        let text = |value: Option<String>| match value {
            Some(value) => value,
            None => String::new(),
        };
        Self {
            name: text(current.name),
            email: text(current.email),
            scope: IdentityScope::Everywhere,
            scopes,
            addresses,
        }
    }

    pub fn identity(&self) -> Option<CommitIdentity> {
        let (name, email) = (self.name.trim(), self.email.trim());
        (!name.is_empty() && !email.is_empty())
            .then(|| CommitIdentity { name: name.to_owned(), email: email.to_owned() })
    }
}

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
    everywhere: IdentityValues,
    effective: IdentityValues,
}

fn text(value: &Option<String>) -> &str {
    match value {
        Some(value) => value,
        None => "",
    }
}

impl IdentityForm {
    pub fn new(
        everywhere: IdentityValues,
        effective: IdentityValues,
        in_view: bool,
        remote: bool,
        addresses: Vec<String>,
    ) -> Self {
        let own = match effective == everywhere {
            true => IdentityScope::Everywhere,
            false => IdentityScope::Repository,
        };
        let (scope, scopes): (_, &'static [IdentityScope]) = match (in_view, remote) {
            (true, false) => (
                own,
                &[IdentityScope::Everywhere, IdentityScope::Repository, IdentityScope::Commit],
            ),
            (true, true) => (IdentityScope::Commit, &[IdentityScope::Commit]),
            (false, _) => (IdentityScope::Everywhere, &[IdentityScope::Everywhere]),
        };
        let mut form = Self {
            name: String::new(),
            email: String::new(),
            scope,
            scopes,
            addresses,
            everywhere,
            effective,
        };
        let shown = form.prefill(scope);
        let (name, email) = (text(&shown.name).to_owned(), text(&shown.email).to_owned());
        form.name = name;
        form.email = email;
        form
    }

    pub fn show(&mut self, shown: CommitIdentity) {
        self.scope = IdentityScope::Commit;
        self.name = shown.name;
        self.email = shown.email;
    }

    fn prefill(&self, scope: IdentityScope) -> &IdentityValues {
        match scope {
            IdentityScope::Everywhere => &self.everywhere,
            IdentityScope::Repository | IdentityScope::Commit => &self.effective,
        }
    }

    pub fn choose(&mut self, scope: IdentityScope) {
        let shown = self.prefill(self.scope);
        if self.name == text(&shown.name) && self.email == text(&shown.email) {
            let next = self.prefill(scope);
            let (name, email) = (text(&next.name).to_owned(), text(&next.email).to_owned());
            self.name = name;
            self.email = email;
        }
        self.scope = scope;
    }

    pub fn identity(&self) -> Option<CommitIdentity> {
        let (name, email) = (self.name.trim(), self.email.trim());
        (!name.is_empty() && !email.is_empty())
            .then(|| CommitIdentity { name: name.to_owned(), email: email.to_owned() })
    }
}

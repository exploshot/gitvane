use shared_types::{MAX_REPOSITORY_ISSUE_PREFIXES, TrackerProject};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectPickerAction {
    Search(String),
    Toggle(String),
    Save,
    Close,
}

pub struct ProjectPicker {
    connection_id: String,
    query: String,
    projects: Vec<TrackerProject>,
    suggested: usize,
    chosen: Vec<String>,
    loading: bool,
}

impl ProjectPicker {
    pub fn new(connection_id: String, chosen: Vec<String>) -> Self {
        let mut picker = Self {
            connection_id,
            query: String::new(),
            projects: Vec::new(),
            suggested: 0,
            chosen,
            loading: true,
        };
        picker.keep_chosen_listed();
        picker
    }

    pub fn load(&mut self, projects: Vec<TrackerProject>, suggested: usize) {
        self.projects = projects;
        self.suggested = suggested;
        self.loading = false;
        self.keep_chosen_listed();
    }

    pub fn fail(&mut self) {
        self.loading = false;
    }

    fn keep_chosen_listed(&mut self) {
        for key in &self.chosen {
            if !self.projects.iter().any(|project| &project.key == key) {
                let project = TrackerProject { key: key.clone(), name: String::new(), icon: None };
                self.projects.push(project);
            }
        }
    }

    pub fn connection_id(&self) -> &str {
        &self.connection_id
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn search(&mut self, query: String) {
        self.query = query;
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    pub fn chosen(&self) -> &[String] {
        &self.chosen
    }

    pub fn is_chosen(&self, key: &str) -> bool {
        self.chosen.iter().any(|chosen| chosen == key)
    }

    pub fn full(&self) -> bool {
        self.chosen.len() >= MAX_REPOSITORY_ISSUE_PREFIXES
    }

    pub fn toggle(&mut self, key: String) {
        if self.is_chosen(&key) {
            self.chosen.retain(|chosen| chosen != &key);
        } else if !self.full() {
            self.chosen.push(key);
        }
    }

    pub fn visible(&self) -> Vec<(&TrackerProject, bool)> {
        let query = self.query.trim().to_lowercase();
        self.projects
            .iter()
            .enumerate()
            .filter(|(_, project)| {
                project.key.to_lowercase().contains(&query)
                    || project.name.to_lowercase().contains(&query)
            })
            .map(|(index, project)| (project, index < self.suggested))
            .collect()
    }
}

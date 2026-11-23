use shared_errors::Result;

use crate::copy;
use crate::model::LoadGate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileViewEffect {
    Stale,
    Applied,
    Failed(String),
}

#[derive(Debug, Default)]
pub struct FileViewModel {
    gate: LoadGate,
    path: String,
    content: String,
}

impl FileViewModel {
    pub fn begin(&mut self, path: &str) -> u64 {
        self.path = path.to_owned();
        self.content.clear();
        self.gate.begin()
    }

    pub fn clear(&mut self) {
        self.gate.begin();
        self.path.clear();
        self.content.clear();
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<Vec<u8>>) -> FileViewEffect {
        if !self.gate.admits(generation) {
            return FileViewEffect::Stale;
        }
        match outcome.map(String::from_utf8) {
            Ok(Ok(content)) => {
                self.content = content;
                FileViewEffect::Applied
            }
            Ok(Err(_)) => FileViewEffect::Failed(copy::FILE_VIEW_NOT_UTF8.to_owned()),
            Err(error) => FileViewEffect::Failed(error.to_string()),
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn content(&self) -> &str {
        &self.content
    }
}

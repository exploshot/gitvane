use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareField {
    Old,
    New,
}

#[derive(Debug, Default)]
pub struct CompareForm {
    open: bool,
    old: String,
    new: String,
}

impl CompareForm {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn text(&self, field: CompareField) -> &str {
        match field {
            CompareField::Old => &self.old,
            CompareField::New => &self.new,
        }
    }

    pub fn edit(&mut self, field: CompareField, text: String) -> bool {
        if text.len() > theme::COMPARE_MAX_REVISION_BYTES {
            return false;
        }
        match field {
            CompareField::Old => self.old = text,
            CompareField::New => self.new = text,
        }
        true
    }

    pub fn request(&self) -> Option<(String, String)> {
        let (old, new) = (self.old.trim(), self.new.trim());
        (!old.is_empty() && !new.is_empty()).then(|| (old.to_owned(), new.to_owned()))
    }
}

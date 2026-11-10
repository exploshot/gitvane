#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldFocus<F>(Option<F>);

impl<F> Default for FieldFocus<F> {
    fn default() -> Self {
        Self(None)
    }
}

impl<F: Copy + PartialEq> FieldFocus<F> {
    pub fn on(field: F) -> Self {
        Self(Some(field))
    }

    pub fn current(&self) -> Option<F> {
        self.0
    }

    pub fn set(&mut self, field: Option<F>) {
        self.0 = field;
    }

    pub fn advance(&mut self, fields: &[F]) {
        self.0 = self.0.and_then(|current| {
            let position = fields.iter().position(|field| *field == current)?;
            fields.get((position + 1) % fields.len()).copied()
        });
    }
}

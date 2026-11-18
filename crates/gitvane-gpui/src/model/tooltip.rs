#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooltipRow {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooltipCard {
    pub title: String,
    pub rows: Vec<TooltipRow>,
}

impl TooltipCard {
    pub fn titled(title: impl Into<String>) -> Self {
        Self { title: title.into(), rows: Vec::new() }
    }

    pub fn row(mut self, label: impl Into<String>, value: impl Into<String>) -> Self {
        self.rows.push(TooltipRow { label: label.into(), value: value.into() });
        self
    }
}

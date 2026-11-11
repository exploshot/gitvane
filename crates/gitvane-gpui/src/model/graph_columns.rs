use crate::copy;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphColumn {
    Author,
    Sha,
    Date,
}

impl GraphColumn {
    pub const ALL: [Self; 3] = [Self::Author, Self::Sha, Self::Date];

    pub fn label(self) -> &'static str {
        match self {
            Self::Author => copy::GRAPH_COLUMN_AUTHOR,
            Self::Sha => copy::GRAPH_COLUMN_SHA,
            Self::Date => copy::GRAPH_COLUMN_DATE,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Author => 0,
            Self::Sha => 1,
            Self::Date => 2,
        }
    }

    fn default_width(self) -> f32 {
        match self {
            Self::Author => theme::COMMIT_AUTHOR_WIDTH_PX,
            Self::Sha => theme::COMMIT_SHA_WIDTH_PX,
            Self::Date => theme::COMMIT_DATE_WIDTH_PX,
        }
    }

    fn bounds(self) -> (f32, f32) {
        match self {
            Self::Author => (theme::GRAPH_AUTHOR_MIN_PX, theme::GRAPH_AUTHOR_MAX_PX),
            Self::Sha => (theme::GRAPH_SHA_MIN_PX, theme::GRAPH_SHA_MAX_PX),
            Self::Date => (theme::GRAPH_DATE_MIN_PX, theme::GRAPH_DATE_MAX_PX),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ColumnDrag {
    column: GraphColumn,
    origin_x: f32,
    origin_width: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphColumns {
    widths: [f32; 3],
    drag: Option<ColumnDrag>,
}

impl Default for GraphColumns {
    fn default() -> Self {
        Self { widths: GraphColumn::ALL.map(GraphColumn::default_width), drag: None }
    }
}

impl GraphColumns {
    pub fn width(&self, column: GraphColumn) -> f32 {
        self.widths[column.index()]
    }

    pub fn dragging(&self) -> Option<GraphColumn> {
        self.drag.map(|drag| drag.column)
    }

    pub fn begin(&mut self, column: GraphColumn, pointer_x: f32) {
        self.drag =
            Some(ColumnDrag { column, origin_x: pointer_x, origin_width: self.width(column) });
    }

    pub fn drag_to(&mut self, pointer_x: f32) {
        let Some(drag) = self.drag else {
            return;
        };
        let (minimum, maximum) = drag.column.bounds();
        self.widths[drag.column.index()] =
            (drag.origin_width + drag.origin_x - pointer_x).clamp(minimum, maximum);
    }

    pub fn end(&mut self) {
        self.drag = None;
    }
}

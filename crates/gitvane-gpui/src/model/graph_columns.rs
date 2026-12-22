use crate::copy;
use crate::theme;

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum GraphColumn {
        Refs => (copy::GRAPH_COLUMN_REFS,),
        Graph => (copy::GRAPH_COLUMN_GRAPH,),
        Message => (copy::GRAPH_COLUMN_MESSAGE,),
        Author => (copy::GRAPH_COLUMN_AUTHOR,),
        When => (copy::GRAPH_COLUMN_WHEN,),
        Sha => (copy::GRAPH_COLUMN_SHA,),
    }
    label: &'static str = 0;
}

const COLLAPSE_ORDER: [GraphColumn; 3] = [GraphColumn::Sha, GraphColumn::When, GraphColumn::Author];
const SHRINK_ORDER: [GraphColumn; 6] = [
    GraphColumn::Sha,
    GraphColumn::Refs,
    GraphColumn::When,
    GraphColumn::Author,
    GraphColumn::Graph,
    GraphColumn::Message,
];

type Widths = [f32; theme::GRAPH_COLUMN_COUNT];

impl GraphColumn {
    pub const ALL: [Self; theme::GRAPH_COLUMN_COUNT] =
        [Self::Refs, Self::Graph, Self::Message, Self::Author, Self::When, Self::Sha];

    pub fn label(self) -> &'static str {
        match self {
            Self::Refs => copy::GRAPH_COLUMN_REFS,
            Self::Graph => copy::GRAPH_COLUMN_GRAPH,
            Self::Message => copy::GRAPH_COLUMN_MESSAGE,
            Self::Author => copy::GRAPH_COLUMN_AUTHOR,
            Self::When => copy::GRAPH_COLUMN_WHEN,
            Self::Sha => copy::GRAPH_COLUMN_SHA,
        }
    }

    pub fn minimum(self) -> f32 {
        theme::GRAPH_COLUMN_MIN_PX[self as usize]
    }

    pub fn maximum(self) -> f32 {
        theme::GRAPH_COLUMN_MAX_PX[self as usize]
    }
}

pub fn rail_width(lanes: usize) -> f32 {
    let rendered = lanes.min(theme::GRAPH_VISIBLE_LANES + 1);
    (rendered as f32 * theme::GRAPH_LANE_WIDTH_PX).max(theme::GRAPH_RAIL_MIN_PX)
}

fn total(widths: &Widths) -> f32 {
    widths.iter().sum()
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ColumnDrag {
    column: GraphColumn,
    origin_x: f32,
    origin_width: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphColumns {
    requested: Widths,
    available: f32,
    message_resized: bool,
    rail_resized: bool,
    drag: Option<ColumnDrag>,
}

impl Default for GraphColumns {
    fn default() -> Self {
        Self {
            requested: theme::GRAPH_COLUMN_DEFAULT_PX,
            available: 0.0,
            message_resized: false,
            rail_resized: false,
            drag: None,
        }
    }
}

impl GraphColumns {
    pub fn set_available(&mut self, width: f32) {
        self.available = width.max(0.0);
    }

    pub fn set_lane_count(&mut self, lanes: usize) {
        if !self.rail_resized {
            self.requested[GraphColumn::Graph as usize] = rail_width(lanes);
        }
    }

    fn effective(&self) -> Widths {
        let mut columns = self.requested;
        if self.available <= 0.0 {
            return columns;
        }
        let mut minima = theme::GRAPH_COLUMN_MIN_PX;
        let mut presentation = minima;
        presentation[GraphColumn::Message as usize] =
            self.requested[GraphColumn::Message as usize].min(theme::GRAPH_MESSAGE_DEFAULT_PX);
        for column in COLLAPSE_ORDER {
            if total(&presentation) <= self.available {
                break;
            }
            let index = column as usize;
            columns[index] = 0.0;
            minima[index] = 0.0;
            presentation[index] = 0.0;
        }
        let mut excess = total(&columns) - self.available.max(total(&minima));
        for column in SHRINK_ORDER {
            if excess <= 0.0 {
                break;
            }
            let index = column as usize;
            let reduction = excess.min(columns[index] - minima[index]);
            columns[index] -= reduction;
            excess -= reduction;
        }
        if !self.message_resized {
            let message = GraphColumn::Message as usize;
            let others = total(&columns) - columns[message];
            columns[message] = columns[message].max(self.available - others);
        }
        columns
    }

    pub fn width(&self, column: GraphColumn) -> f32 {
        self.effective()[column as usize]
    }

    pub fn fills(&self, column: GraphColumn) -> bool {
        column == GraphColumn::Message && !self.message_resized
    }

    pub fn dragging(&self) -> Option<GraphColumn> {
        self.drag.map(|drag| drag.column)
    }

    pub fn begin(&mut self, column: GraphColumn, pointer_x: f32) {
        self.drag =
            Some(ColumnDrag { column, origin_x: pointer_x, origin_width: self.width(column) });
    }

    pub fn reset(&mut self, column: GraphColumn) {
        self.requested[column as usize] = theme::GRAPH_COLUMN_DEFAULT_PX[column as usize];
        self.message_resized &= column != GraphColumn::Message;
        self.rail_resized &= column != GraphColumn::Graph;
        self.drag = None;
    }

    pub fn drag_to(&mut self, pointer_x: f32) {
        let Some(drag) = self.drag else {
            return;
        };
        let column = drag.column;
        self.requested[column as usize] = (drag.origin_width + pointer_x - drag.origin_x)
            .clamp(column.minimum(), column.maximum());
        self.message_resized |= column == GraphColumn::Message;
        self.rail_resized |= column == GraphColumn::Graph;
    }

    pub fn end(&mut self) {
        self.drag = None;
    }
}

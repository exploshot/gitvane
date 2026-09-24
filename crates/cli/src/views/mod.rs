mod commit;
mod conflicts;
mod rebase;
mod reset;
mod revert;
mod stage;
mod status;
mod worktrees;

pub use commit::render as commit;
pub use conflicts::{list as conflicts_list, resolve as conflicts_resolve};
pub use rebase::{
    abort as rebase_abort, execution as rebase_execution, plan as rebase_plan,
    recoveries as rebase_recoveries,
};
pub use reset::render as reset;
pub use revert::render as revert;
pub use stage::{staged, unstaged};
pub use status::render as status;
use unicode_width::UnicodeWidthStr;
pub use worktrees::render as worktrees;

const ERROR_PREFIX: &str = "error: ";
const COLUMN_GAP: &str = "  ";

pub fn sanitize(value: &str) -> String {
    let mut safe = String::new();
    for character in value.chars() {
        match character {
            '\n' => safe.push_str("\\n"),
            '\r' => safe.push_str("\\r"),
            '\t' => safe.push_str("\\t"),
            value
                if value.is_control()
                    || matches!(value, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                safe.extend(value.escape_unicode());
            }
            value => safe.push(value),
        }
    }
    safe
}

pub fn error(message: &str) -> String {
    format!("{ERROR_PREFIX}{}\n", sanitize(message))
}

pub fn render_table<const C: usize>(
    title: &str,
    headers: [&str; C],
    mut rows: Vec<[String; C]>,
) -> String {
    rows.insert(0, headers.map(str::to_owned));
    let mut widths = [0; C];
    for row in &rows {
        for (width, value) in widths.iter_mut().zip(row) {
            *width = (*width).max(UnicodeWidthStr::width(value.as_str()));
        }
    }
    let mut output = format!("{title}\n");
    for row in rows {
        for (index, value) in row.iter().enumerate() {
            output.push_str(value);
            if index + 1 < C {
                output
                    .push_str(&" ".repeat(widths[index] - UnicodeWidthStr::width(value.as_str())));
                output.push_str(COLUMN_GAP);
            }
        }
        output.push('\n');
    }
    output
}

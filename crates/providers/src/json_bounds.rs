use serde_json::Value;

#[derive(Clone, Copy)]
pub(crate) struct Budgets {
    pub(crate) depth: usize,
    pub(crate) nodes: usize,
    pub(crate) collection: usize,
    pub(crate) string: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Violation {
    Depth,
    Nesting,
    Nodes,
    Collection,
    Key,
    String,
}

pub(crate) fn check_depth(bytes: &[u8], limit: usize) -> Result<(), Violation> {
    let mut depth = 0_usize;
    let mut string = false;
    let mut escaped = false;
    for byte in bytes {
        if string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                string = false;
            }
        } else {
            match byte {
                b'"' => string = true,
                b'[' | b'{' => {
                    depth += 1;
                    if depth > limit {
                        return Err(Violation::Depth);
                    }
                }
                b']' | b'}' => {
                    depth = depth.checked_sub(1).ok_or(Violation::Nesting)?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

pub(crate) fn check_value(value: &Value, budgets: Budgets) -> Result<(), Violation> {
    let mut nodes = 0;
    visit_value(value, &mut nodes, budgets)
}

fn visit_value(value: &Value, nodes: &mut usize, budgets: Budgets) -> Result<(), Violation> {
    *nodes += 1;
    if *nodes > budgets.nodes {
        return Err(Violation::Nodes);
    }
    match value {
        Value::Array(values) => {
            if values.len() > budgets.collection {
                return Err(Violation::Collection);
            }
            for value in values {
                visit_value(value, nodes, budgets)?;
            }
        }
        Value::Object(values) => {
            if values.len() > budgets.collection {
                return Err(Violation::Collection);
            }
            for (key, value) in values {
                if key.len() > budgets.string {
                    return Err(Violation::Key);
                }
                visit_value(value, nodes, budgets)?;
            }
        }
        Value::String(value) if value.len() > budgets.string => {
            return Err(Violation::String);
        }
        _ => {}
    }
    Ok(())
}

-- see NGG-449: no CHECK constraint references this column, so SQLite drops it
-- in place; rebuilding stack_operation would cascade-delete every step row.
ALTER TABLE stack_operation DROP COLUMN merge_base_collapse_json;

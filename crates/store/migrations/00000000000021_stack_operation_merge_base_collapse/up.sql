-- see NGG-449: an operation journalled before this column existed carries no
-- recorded collapse diagnostic, so legacy rows stay NULL rather than claim none.
ALTER TABLE stack_operation ADD COLUMN merge_base_collapse_json TEXT;

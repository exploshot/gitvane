ALTER TABLE preview_settings ADD COLUMN proposal_layers_json TEXT NOT NULL DEFAULT '[]';
UPDATE preview_settings SET proposal_layers_json = json_array(json_object('scope', json_object('kind', 'repository'), 'proposal', json(proposal_json)));
ALTER TABLE preview_sessions ADD COLUMN worktree_common_path TEXT;
ALTER TABLE preview_sessions ADD COLUMN worktree_name TEXT;
ALTER TABLE preview_sessions ADD COLUMN worktree_path TEXT;

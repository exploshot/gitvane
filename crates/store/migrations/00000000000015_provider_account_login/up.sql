-- see NGG-339: remote_account_id is the provider's numeric id, so a reviewer
-- filter keyed on it never matches a login; rows written before this stay NULL.
ALTER TABLE provider_account ADD COLUMN login TEXT;

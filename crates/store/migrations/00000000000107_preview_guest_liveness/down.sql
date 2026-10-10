ALTER TABLE preview_vm_ownership ADD COLUMN process_identity TEXT;
UPDATE preview_vm_ownership SET process_identity = json_extract(guest_liveness_json, '$.processIdentity') WHERE json_type(guest_liveness_json, '$.processIdentity') = 'text';
ALTER TABLE preview_vm_ownership DROP COLUMN guest_liveness_json;

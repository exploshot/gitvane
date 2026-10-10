ALTER TABLE preview_vm_ownership ADD COLUMN guest_liveness_json TEXT NOT NULL DEFAULT '"unknown"';
UPDATE preview_vm_ownership SET guest_liveness_json = json_object('processIdentity', process_identity) WHERE process_identity IS NOT NULL;
ALTER TABLE preview_vm_ownership DROP COLUMN process_identity;

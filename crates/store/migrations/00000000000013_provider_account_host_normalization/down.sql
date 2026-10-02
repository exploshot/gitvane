-- see NGG-344: normalizing is lossy - the pre-normalized spelling is stored
-- nowhere - so migration 13 has no faithful inverse and reverts to a no-op.
SELECT 1;

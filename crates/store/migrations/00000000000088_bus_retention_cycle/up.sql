ALTER TABLE bus_retention_cursor ADD COLUMN high_water_sent_at_ms INTEGER;
ALTER TABLE bus_retention_cursor ADD COLUMN high_water_seq INTEGER;
UPDATE bus_retention_cursor SET sent_at_ms = -9223372036854775808, seq = 0;

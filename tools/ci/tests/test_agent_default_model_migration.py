import json
import sqlite3
import unittest
from pathlib import Path


MIGRATION = Path(__file__).resolve().parents[3] / "crates/store/migrations/00000000000122_agent_default_models"
ENCODING_VERSION = b"\x01"
EXPECTED_ROWS = 2


class AgentDefaultModelMigrationTest(unittest.TestCase):
    def test_existing_settings_gain_empty_model_choices_and_rollback_removes_them(self):
        connection = sqlite3.connect(":memory:")
        connection.execute("CREATE TABLE durable_app_settings (record_key TEXT PRIMARY KEY, payload BLOB NOT NULL)")
        settings = {"agents": {"reviewerCli": "codex", "featureCli": "codex", "conflictCli": "claudeCode"}}
        payload = ENCODING_VERSION + json.dumps(settings).encode()
        connection.executemany(
            "INSERT INTO durable_app_settings (record_key, payload) VALUES (?, ?)",
            [("current", payload), ("other", payload)],
        )
        self.assertEqual(connection.execute("SELECT count(*) FROM durable_app_settings").fetchone()[0], EXPECTED_ROWS)
        connection.executescript((MIGRATION / "up.sql").read_text())
        rows = connection.execute("SELECT record_key, payload FROM durable_app_settings ORDER BY record_key").fetchall()
        self.assertEqual(len(rows), EXPECTED_ROWS)
        current = json.loads(rows[0][1][1:])
        self.assertEqual(rows[0][0], "current")
        self.assertEqual(rows[0][1][0:1], ENCODING_VERSION)
        self.assertEqual(current["agents"]["codexModel"], None)
        self.assertEqual(current["agents"]["claudeCodeModel"], None)
        self.assertEqual(rows[1], ("other", payload))
        connection.executescript((MIGRATION / "down.sql").read_text())
        rolled_back = json.loads(connection.execute("SELECT payload FROM durable_app_settings WHERE record_key = 'current'").fetchone()[0][1:])
        self.assertEqual(rolled_back, settings)


if __name__ == "__main__":
    unittest.main()

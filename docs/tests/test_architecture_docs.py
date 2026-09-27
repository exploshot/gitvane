from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
CLAUDE = (ROOT / "CLAUDE.md").read_text()
PLAN = (ROOT / "docs/architecture-plan.md").read_text()


class ArchitectureDocsTest(unittest.TestCase):
    def test_recorded_counts_match_source(self):
        source = (ROOT / "src-tauri/src/lib.rs").read_text()
        marker = "tauri_specta::collect_commands!["
        self.assertEqual(source.count(marker), 1)
        commands = source.split(marker, 1)[1].split("])", 1)[0]
        registered = re.findall(r"^\s*[A-Za-z_][\w:]*,\s*$", commands, re.M)
        migrations = list((ROOT / "crates/store/migrations").glob("*/up.sql"))
        stores = sum(
            len(re.findall(r"\bdefineStore\s*\(", path.read_text()))
            for path in (ROOT / "src/stores").rglob("*.ts")
        )
        self.assertGreater(len(registered), 0)
        self.assertGreater(len(migrations), 0)
        self.assertGreater(stores, 0)
        self.assertIn(f"{len(registered)} registered typed IPC commands", CLAUDE)
        self.assertIn(f"{len(migrations)} Diesel migrations", CLAUDE)
        self.assertIn(f"{stores} Pinia stores", CLAUDE)

    def test_committed_architecture_matches_source(self):
        schema = (ROOT / "crates/store/src/schema.rs").read_text()
        workspace = (ROOT / "Cargo.toml").read_text()
        agents = (ROOT / "crates/agents/src/lib.rs").read_text()
        version = re.search(r"pub const SCHEMA_VERSION: u32 = (\d+);", schema)
        self.assertIsNotNone(version)
        self.assertIn('"crates/gitvane-core"', workspace)
        self.assertIn("diesel =", workspace)
        self.assertIn("start_owned_worker", agents)
        self.assertIn(f"Schema {version.group(1)}", PLAN)
        self.assertIn("Diesel/SQLite", PLAN)
        self.assertIn("start_owned_worker", PLAN)
        self.assertIn("`crates/gitvane-core/`", CLAUDE)

    def test_cli_description_covers_registered_commands(self):
        commands = (ROOT / "crates/cli/src/commands/mod.rs").read_text()
        cli_row = next(line for line in CLAUDE.splitlines() if line.startswith("| `crates/cli/`"))
        for name, description in (
            ("Mcp", "MCP"),
            ("Pr", "PR"),
            ("Review", "review"),
            ("Status", "status"),
            ("Commit", "Git read/mutation"),
        ):
            self.assertRegex(commands, rf"(?m)^    {name}(?:\s|\{{|,)")
            self.assertIn(description, cli_row)
        self.assertNotIn("(`worktree list`)", cli_row)


if __name__ == "__main__":
    unittest.main()
